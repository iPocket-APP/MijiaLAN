// AppleTCPServer.swift
// Modified for MijiaLAN; see Vendor/hap-swift/README.md for the changes.
// Copyright 2026 Monagle Pty Ltd

#if canImport(Network)
import Foundation
import MijiaSupport
import Network
import Logging
import HAPCore
import HAPCrypto
import HAPTransport

// MARK: - HAPConnectionContext

/// Per-connection state: own state machines, session, and receive buffer.
///
/// The receive loop admits one processing call at a time, including across actor
/// suspensions. Responses and events submit encrypted bytes through HAPSession.
private actor HAPConnectionContext {
    var buffer = Data()
    /// Decrypted bytes of a request that spans several frames; each frame carries at most 1024 plaintext bytes.
    var pendingPlaintext = Data()
    /// A peer that never completes a request cannot grow `pendingPlaintext` past this.
    static let maxPendingPlaintext = 64 * 1024
    let session = HAPSession()
    let charProtocol: CharacteristicProtocol
    let pairVerifyStateMachine: PairVerifyStateMachine
    let connectionID: Int
    nonisolated let trace: HAPConnectionTrace
    let pairingConnections: HAPPairingConnectionIndex
    let send: @Sendable (Data, HAPConnectionDiagnostic.RequestID?) -> Void
    /// Keep EVENTs behind the HTTP response, including while a fragmented request is still arriving.
    /// Actor isolation alone does not prevent an event from entering while a request handler awaits I/O.
    private var responsePending = false
    private var pendingEvents: [Data] = []
    private var flushingEvents = false
    init(
        bridge: HAPBridge,
        setupCode: String,
        identity: HAPIdentity,
        pairingStore: any PairingStore,
        deviceID: String,
        connectionID: Int,
        trace: HAPConnectionTrace,
        pairingConnections: HAPPairingConnectionIndex,
        send: @escaping @Sendable (Data, HAPConnectionDiagnostic.RequestID?) -> Void,
        onPairingChange: (@Sendable () async -> Void)? = nil,
        onHandshake: (@Sendable (HAPHandshakeEvent) -> Void)? = nil
    ) {
        self.connectionID = connectionID
        self.trace = trace
        self.pairingConnections = pairingConnections
        self.send = send
        let recordHandshake: @Sendable (HAPHandshakeEvent) -> Void = { event in
            trace.handshake(event)
            onHandshake?(event)
        }
        let pairing = PairingStateMachine(
            setupCode: setupCode, identity: identity, pairingStore: pairingStore, deviceID: deviceID,
            onHandshake: recordHandshake,
            onCompleted: { pairingConnections.record($0, connection: connectionID) }
        )
        let pairVerify = PairVerifyStateMachine(
            identity: identity, pairingStore: pairingStore, deviceID: deviceID, onHandshake: recordHandshake
        )
        self.pairVerifyStateMachine = pairVerify
        self.charProtocol = CharacteristicProtocol(
            bridge: bridge,
            pairingStateMachine: pairing,
            pairVerifyStateMachine: pairVerify,
            pairingStore: pairingStore,
            identity: identity,
            connectionID: connectionID,
            onPairingChange: onPairingChange,
            onHandshake: recordHandshake
        )
    }

    // MARK: - Outgoing encryption (for event notifications)

    /// Submit EVENT bytes in the same actor-isolated order as response encryption.
    func sendEvent(_ data: Data, logger: Logger, connectionID: Int) async {
        guard await session.isEncrypted else { return }
        pendingEvents.append(data)
        logger.debug("Connection \(connectionID): queued event (\(data.count) bytes), response pending: \(responsePending)")
        await flushEvents(logger: logger, connectionID: connectionID)
    }

    private func flushEvents(logger: Logger, connectionID: Int) async {
        guard !responsePending, !flushingEvents else { return }
        flushingEvents = true
        defer { flushingEvents = false }
        while !responsePending, !pendingEvents.isEmpty {
            let data = pendingEvents.removeFirst()
            do {
                try await session.encryptAndSend(data) { [send] in send($0, nil) }
                logger.debug("Connection \(connectionID): submitted event (\(data.count) plaintext bytes)")
            } catch {
                logger.debug("Connection \(connectionID): event encryption failed: \(error)")
                return
            }
        }
    }

    // MARK: - Data processing

    /// Append newly-received bytes to the buffer and process as many complete
    /// frames as possible. The receive loop awaits this before requesting more bytes.
    /// Returns the reason TCP must close when the session can no longer process requests.
    func process(incoming data: Data, logger: Logger, connectionID: Int) async -> HAPConnectionDiagnostic.CloseReason? {
        responsePending = true
        buffer.append(data)
        trace.buffering(buffer.count + pendingPlaintext.count)
        defer { trace.buffering(buffer.count + pendingPlaintext.count) }

        while !buffer.isEmpty {
            if await session.isEncrypted {
                // --- Encrypted phase ---
                // Actor-isolated properties cannot be passed inout across actor hops.
                // The receive loop waits for processing, so this prefix remains owned
                // by this request while the session actor decrypts it.
                let bytesAvailable = buffer.count
                logger.trace("Connection \(connectionID): encrypted data received (\(bytesAvailable) bytes buffered)")
                var localBuffer = buffer
                let plaintext: Data
                do {
                    guard let decrypted = try await session.decryptFrame(from: &localBuffer) else {
                        logger.trace("Connection \(connectionID): incomplete encrypted frame, waiting for more data")
                        break // incomplete frame — wait for more data
                    }
                    plaintext = decrypted
                } catch {
                    logger.error("Connection \(connectionID): session decrypt failed (frame format or key mismatch): \(error)")
                    return .invalidFrame
                }
                let consumed = bytesAvailable - localBuffer.count
                buffer.removeFirst(consumed)
                logger.debug("Connection \(connectionID): decrypted \(plaintext.count) bytes (\(consumed) bytes consumed)")

                // A request larger than one frame, such as iOS subscribing to every characteristic of a big
                // bridge at once, arrives in pieces: keep the decrypted bytes until the whole request is here.
                pendingPlaintext.append(plaintext)
                guard pendingPlaintext.count <= Self.maxPendingPlaintext else {
                    logger.error("Connection \(connectionID): no complete request in \(pendingPlaintext.count) decrypted bytes, closing connection")
                    return .requestTooLarge
                }
                loop: while true {
                    switch HTTPProtocol.inspectRequest(in: pendingPlaintext, maxRequestLength: Self.maxPendingPlaintext) {
                    case .invalid:
                        logger.debug("Connection \(connectionID): malformed decrypted HTTP request header, closing connection")
                        return .invalidRequest
                    case .incomplete:
                        break loop
                    case .complete(let length):
                        let requestData = Data(pendingPlaintext.prefix(length))
                        pendingPlaintext.removeFirst(length)
                        guard let request = HTTPProtocol.parseRequest(from: requestData) else {
                            logger.debug("Connection \(connectionID): failed to parse decrypted request (\(requestData.count) bytes plaintext)")
                            return .invalidRequest
                        }

                        let diagnosticRequest = trace.receive(request)
                        trace.buffering(buffer.count + pendingPlaintext.count)
                        let started = MonotonicClock.now
                        let response: HTTPResponse
                        do {
                            response = try await charProtocol.handleRequest(request)
                        } catch {
                            logger.error("Connection \(connectionID): request handler error: \(error)")
                            response = HTTPProtocol.errorResponse(status: 500, message: "Internal Server Error")
                        }

                        let responseData = HTTPProtocol.serializeResponse(response)
                        if let diagnosticRequest { trace.response(diagnosticRequest, response) }
                        logger.debug("Connection \(connectionID): response \(response.statusCode), \(response.body.count) body bytes after \(started.duration(to: .now))")
                        do {
                            try await session.encryptAndSend(responseData) { [send] in send($0, diagnosticRequest) }
                        } catch {
                            logger.error("Connection \(connectionID): response encryption failed: \(error)")
                            return .responseEncryptionFailed
                        }
                    }
                }
                if !pendingPlaintext.isEmpty {
                    logger.debug("Connection \(connectionID): request incomplete (\(pendingPlaintext.count) bytes so far), waiting for the next frame")
                }

            } else {
                // --- Plaintext phase (pair-setup / pair-verify) ---
                switch HTTPProtocol.inspectRequest(in: buffer, maxRequestLength: Self.maxPendingPlaintext) {
                case .invalid:
                    logger.debug("Connection \(connectionID): malformed plaintext HTTP request header, closing connection")
                    return .invalidRequest
                case .incomplete:
                    break
                case .complete(let length):
                    let requestData = Data(buffer.prefix(length))
                    guard let request = HTTPProtocol.parseRequest(from: requestData) else {
                        return .invalidRequest
                    }
                    buffer.removeFirst(length)

                    let diagnosticRequest = trace.receive(request)
                    trace.buffering(pendingPlaintext.count)
                    let response: HTTPResponse
                    do {
                        response = try await charProtocol.handleRequest(request)
                    } catch {
                        logger.error("Connection \(connectionID): request handler error: \(error)")
                        response = HTTPProtocol.errorResponse(status: 500, message: "Internal Server Error")
                    }

                    let responseData = HTTPProtocol.serializeResponse(response)
                    if let diagnosticRequest { trace.response(diagnosticRequest, response) }
                    send(responseData, diagnosticRequest)

                    // If pair-verify just completed (M4 sent), promote this connection
                    // to encrypted mode.  All subsequent data from iOS will be encrypted.
                    if let keys = await pairVerifyStateMachine.sessionKeys() {
                        if let controller = await pairVerifyStateMachine.verifiedControllerIdentifier {
                            trace.linkToPairSetup(pairingConnections.connection(for: controller))
                        }
                        await session.establishSession(readKey: keys.readKey, writeKey: keys.writeKey)
                        trace.encrypted()
                        logger.info("Connection \(connectionID): session encryption established")
                    }
                    continue
                }
                break
            }
        }
        // All complete HTTP responses have been submitted through HAPSession. A remaining partial frame or
        // HTTP request still owns the next response slot; resume event delivery after its final fragment.
        responsePending = !buffer.isEmpty || !pendingPlaintext.isEmpty
        await flushEvents(logger: logger, connectionID: connectionID)
        return nil
    }
}

// MARK: - AppleTCPServer

public final class AppleTCPServer: HAPServer, @unchecked Sendable {
    private let lock = NSLock()
    private var listener: NWListener?
    private var connections: [Int: NWConnection] = [:]
    private var contexts: [Int: HAPConnectionContext] = [:]
    private var closedTraces: [HAPConnectionTrace] = []
    private let pairingConnections = HAPPairingConnectionIndex()
    private var nextConnectionID = 0
    private let logger: Logger

    // Stored for creating per-connection contexts
    private let bridge: HAPBridge
    private let setupCode: String
    private let identity: HAPIdentity
    private let pairingStore: any PairingStore
    private let deviceID: String
    private let onHandshake: (@Sendable (Int, HAPHandshakeEvent) -> Void)?
    // Set after init by AppleHAPService.start() — must be configured before
    // any connection can trigger a pairing change.
    var onPairingChange: (@Sendable () async -> Void)?

    private var _port: UInt16 = 0

    public var port: UInt16 {
        lock.withLock { _port }
    }

    public func diagnosticConnections() -> [HAPConnectionDiagnostic] {
        let (closed, open) = lock.withLock { (closedTraces, contexts.values.map(\.trace)) }
        let activeSnapshots = open.map { $0.snapshot() }.sorted { $0.connection < $1.connection }
        var boundedActive: [HAPConnectionDiagnostic] = []
        for bucket in HAPConnectionDiagnostic.RetentionBucket.allCases {
            boundedActive += activeSnapshots.filter { $0.retentionBucket == bucket }.suffix(bucket.limit)
        }
        return (closed.map { $0.snapshot() } + boundedActive).sorted { $0.connection < $1.connection }
    }

    public init(
        bridge: HAPBridge,
        setupCode: String,
        identity: HAPIdentity,
        pairingStore: any PairingStore,
        deviceID: String,
        logger: Logger = Logger(label: "hap.apple.tcp"),
        onHandshake: (@Sendable (Int, HAPHandshakeEvent) -> Void)? = nil
    ) {
        self.bridge = bridge
        self.setupCode = setupCode
        self.identity = identity
        self.pairingStore = pairingStore
        self.deviceID = deviceID
        self.logger = logger
        self.onHandshake = onHandshake
    }

    // MARK: - HAPServer

    public func start(port: UInt16) async throws {
        try await start(port: port, loopbackOnly: false)
    }

    public func start(port: UInt16, loopbackOnly: Bool) async throws {
        let params = NWParameters.tcp
        if loopbackOnly { params.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: NWEndpoint.Port(rawValue: port)!) }
        let listener: NWListener
        if port == 0 {
            listener = try NWListener(using: params)
        } else {
            listener = try NWListener(using: params, on: NWEndpoint.Port(rawValue: port)!)
        }

        listener.newConnectionHandler = { [weak self] connection in
            self?.handleNewConnection(connection)
        }

        // Set the state handler BEFORE start() to eliminate the race where .ready
        // fires between start() and a second handler assignment.
        // The continuation is wrapped in a one-shot box because multiple states
        // (.ready then .cancelled) can fire over the listener's lifetime — only
        // the first resume is valid.
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            // One-shot wrapper: the first resume() consumes the continuation;
            // subsequent calls are no-ops.  The listener starts on a global queue,
            // which is concurrent, so two state updates can overlap: take the
            // continuation under a lock, or both could resume it and trap.
            final class ContinuationBox: @unchecked Sendable {
                private let lock = NSLock()
                private var continuation: CheckedContinuation<Void, Error>?
                init(_ continuation: CheckedContinuation<Void, Error>) {
                    self.continuation = continuation
                }
                func resume() { take()?.resume() }
                func resume(throwing error: Error) { take()?.resume(throwing: error) }
                private func take() -> CheckedContinuation<Void, Error>? {
                    lock.withLock {
                        defer { continuation = nil }
                        return continuation
                    }
                }
            }
            let box = ContinuationBox(continuation)

            listener.stateUpdateHandler = { [weak self] state in
                guard let self else { return }
                switch state {
                case .ready:
                    if let actualPort = listener.port?.rawValue {
                        self.lock.withLock { self._port = actualPort }
                        self.logger.info("HAP server listening on port \(actualPort)")
                    }
                    box.resume()
                case .failed(let error):
                    self.logger.error("HAP listener failed: \(error)")
                    box.resume(throwing: error)
                case .cancelled:
                    self.logger.debug("HAP listener cancelled")
                    box.resume(throwing: HAPError.unavailable)
                default:
                    break
                }
            }
            listener.start(queue: .global(qos: .userInitiated))
        }

        self.lock.withLock { self.listener = listener }
    }

    public func stop() async {
        let (currentListener, currentConnections) = lock.withLock {
            let l = self.listener
            let c = self.connections
            self.listener = nil
            _port = 0
            for context in contexts.values {
                retainClosed(context.trace, reason: .bridgeStopped)
            }
            self.connections.removeAll()
            self.contexts.removeAll()
            return (l, c)
        }

        for (_, connection) in currentConnections {
            connection.cancel()
        }
        currentListener?.cancel()
        logger.info("HAP server stopped")
    }

    // MARK: - Connection Handling

    private func handleNewConnection(_ connection: NWConnection) {
        let connectionID = lock.withLock {
            let id = nextConnectionID
            nextConnectionID += 1
            let trace = HAPConnectionTrace(connection: id)
            connections[id] = connection
            contexts[id] = HAPConnectionContext(
                bridge: bridge,
                setupCode: setupCode,
                identity: identity,
                pairingStore: pairingStore,
                deviceID: deviceID,
                connectionID: id,
                trace: trace,
                pairingConnections: pairingConnections,
                send: { [logger = self.logger] data, requestKind in
                    let count = data.count
                    connection.send(content: data, completion: .contentProcessed { error in
                        if let requestKind { trace.sent(requestKind, error: error) }
                        if let error { logger.debug("Connection \(id) send error: \(error)") }
                        else { logger.debug("Connection \(id): socket accepted \(count) bytes") }
                    })
                },
                onPairingChange: self.onPairingChange,
                onHandshake: { [onHandshake] event in onHandshake?(id, event) }
            )
            return id
        }

        logger.debug("New HAP connection \(connectionID) from \(connection.endpoint)")

        connection.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            switch state {
            case .ready:
                self.logger.debug("Connection \(connectionID) ready")
                self.lock.withLock { self.contexts[connectionID]?.trace.ready() }
                self.receiveData(connection: connection, connectionID: connectionID)
            case .failed(let error):
                self.logger.debug("Connection \(connectionID) failed: \(error)")
                self.removeConnection(connectionID, reason: .networkError, error: error)
            case .cancelled:
                self.logger.debug("Connection \(connectionID) cancelled")
                self.removeConnection(connectionID, reason: .cancelled)
            default:
                break
            }
        }

        connection.start(queue: .global(qos: .userInitiated))
    }

    private func receiveData(connection: NWConnection, connectionID: Int) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] content, _, isComplete, error in
            guard let self else { return }

            // One processing task at a time preserves TCP byte order across actor
            // suspensions and prevents two tasks from decrypting the same buffer.
            Task { @concurrent in
                if let data = content, !data.isEmpty {
                    guard let context = self.lock.withLock({ self.contexts[connectionID] }) else { return }
                    if let reason = await context.process(incoming: data, logger: self.logger, connectionID: connectionID) {
                        self.removeConnection(connectionID, reason: reason)
                        return
                    }
                }

                if let error {
                    self.logger.debug("Connection \(connectionID) receive error: \(error)")
                    self.removeConnection(connectionID, reason: .networkError, error: error)
                } else if isComplete {
                    self.logger.debug("Connection \(connectionID): peer ended receive stream")
                    self.removeConnection(connectionID, reason: .peerClosed)
                } else {
                    self.receiveData(connection: connection, connectionID: connectionID)
                }
            }
        }
    }

    private func removeConnection(_ connectionID: Int, reason: HAPConnectionDiagnostic.CloseReason, error: NWError? = nil) {
        let connection = lock.withLock {
            if let context = contexts.removeValue(forKey: connectionID) {
                retainClosed(context.trace, reason: reason, error: error)
            }
            return connections.removeValue(forKey: connectionID)
        }
        guard let connection else { return }
        connection.cancel()

        // Clean up event subscriptions for this connection
        Task {
            await bridge.unsubscribeAll(connectionID: connectionID)
        }
    }

    /// Called under the server lock. Ordinary reconnects and unrelated traffic must not evict Pair Setup
    /// or the linked Pair-Verify / accessory-database evidence that confirms it.
    private func retainClosed(_ trace: HAPConnectionTrace, reason: HAPConnectionDiagnostic.CloseReason, error: NWError? = nil) {
        trace.end(reason, error: error)
        let bucket = trace.snapshot().retentionBucket
        let sameKind = closedTraces.indices.filter { closedTraces[$0].snapshot().retentionBucket == bucket }
        if sameKind.count >= bucket.limit, let oldest = sameKind.first { closedTraces.remove(at: oldest) }
        closedTraces.append(trace)
    }

    // MARK: - Event Notifications

    /// Send a pre-built EVENT/1.0 payload to a specific connection, encrypted
    /// with that connection's session keys.
    func sendEvent(_ eventData: Data, to connectionID: Int) async {
        guard let context = lock.withLock({ contexts[connectionID] }) else { return }
        await context.sendEvent(eventData, logger: logger, connectionID: connectionID)
    }
}
#endif
