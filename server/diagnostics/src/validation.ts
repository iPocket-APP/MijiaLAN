export class HttpError extends Error {
	readonly status: number;

	constructor(status: number, message: string) {
		super(message);
		this.status = status;
	}
}

export type ReadingValueKind = "bool" | "number" | "string" | "array" | "object" | "null" | "none";

export type ValidationFailureReason =
	| "typeMismatch"
	| "invalidBoolean"
	| "nonFiniteNumber"
	| "belowMinimum"
	| "aboveMaximum"
	| "unsupportedFormat";

export type DiagnosticReadMethod = "get_properties" | "legacyMiio";

export type DiagnosticSubnetRelation = "sameSubnet" | "differentSubnet" | "noIPv4Interface";

export type DiagnosticSpecAccess = "miot" | "miotAndGatt" | "gattOnly" | "legacyMiio";

export type DiagnosticAddedVia = "cloud" | "manual";

export type DiagnosticDiscoveryOutcome = "completed" | "failed" | "preview";

export interface DiagnosticDeviceProtocol {
	specAccess: DiagnosticSpecAccess;
	cloudPid?: number;
	addedVia?: DiagnosticAddedVia;
}

export interface DiagnosticNetworkSummary {
	ipv4Interfaces: number;
	utunActive: boolean;
	multipleDeviceSubnets: boolean;
	duplicateHostCount: number;
}

export interface DiagnosticLanDiscovery {
	outcome: DiagnosticDiscoveryOutcome;
	respondingCount?: number;
	matchedCount?: number;
	addressChangedCount?: number;
	failureKind?: string;
}

export interface DiagnosticHomeKitSummary {
	bonjourSelfVisible?: boolean;
	controllerCount?: number;
	recentTCPConnections: number;
	failedRequests: number;
}

export interface DiagnosticSkippedDeviceGroup {
	model: string;
	reason: string;
	count: number;
}

export interface DiagnosticDeviceLan {
	readMethod?: DiagnosticReadMethod;
	firmware?: string;
	probeFailure?: string;
	discoveryMatched?: boolean;
	subnetRelation?: DiagnosticSubnetRelation;
	reads?: number;
	failures?: number;
	timeouts?: number;
	batchLimit?: number;
	suppressedProperties?: number;
	backoffSeconds?: number;
}

export interface DiagnosticHomeService {
	type: string;
	primary: boolean;
	sources: string[];
}

export interface DiagnosticDeviceHome {
	services: DiagnosticHomeService[];
	excludedCount?: number;
	omittedCount?: number;
}

export type DiagnosticCommandSource = "mac" | "appleHome";
export type DiagnosticCommandOutcome = "prepared" | "accepted" | "confirmed" | "failed";

export interface DiagnosticCommandSummary {
	source: DiagnosticCommandSource;
	capability: string;
	outcome: DiagnosticCommandOutcome;
	errorCode?: string;
}

export interface DiagnosticReading {
	id: string;
	name: string;
	valueKind: ReadingValueKind;
	code?: number;
	error?: string;
	validationReason?: ValidationFailureReason;
}

export interface DiagnosticReadFailure {
	service: string;
	characteristic: string;
	source: string;
	status: number;
}

export interface DiagnosticDevice {
	id: string;
	model: string;
	health: string;
	homeIncluded: boolean;
	homeKitSupported: boolean;
	specType?: string;
	protocol?: DiagnosticDeviceProtocol;
	findings?: string[];
	readableCount?: number;
	unreadCount?: number;
	offlineReadFailureCount?: number;
	lastError?: string;
	retryFailures?: number;
	isProbing?: boolean;
	lan?: DiagnosticDeviceLan;
	home?: DiagnosticDeviceHome;
	recentCommands?: DiagnosticCommandSummary[];
	readings: DiagnosticReading[];
	homeKitReadFailures: DiagnosticReadFailure[];
}

export interface DiagnosticMissingSpecDevice {
	id: string;
	model: string;
	specType?: string;
	cloudPid?: number;
	addedVia?: DiagnosticAddedVia;
	discoveryMatched?: boolean;
	probeFailure?: string;
	subnetRelation?: DiagnosticSubnetRelation;
}

export type ClientPlatform = "macos" | "windows" | "linux" | "nas";

export type FeedbackCategory = "pairing" | "offline" | "control" | "status" | "other";

export type FollowUpOutcome = "still_reproducing" | "verified_fixed";

export interface DiagnosticFeedback {
	category?: FeedbackCategory;
	message?: string;
}

export interface DiagnosticFollowUp {
	parentCode: string;
	outcome: FollowUpOutcome;
	previousAppVersion?: string;
	previousFindings?: string[];
	resolvedFindings?: string[];
}

export interface DiagnosticReportPayload {
	schema: 2;
	platform?: ClientPlatform;
	feedback?: DiagnosticFeedback;
	followUp?: DiagnosticFollowUp;
	findings?: string[];
	network?: DiagnosticNetworkSummary;
	lanDiscovery?: DiagnosticLanDiscovery;
	homeKit?: DiagnosticHomeKitSummary;
	skippedDevices?: DiagnosticSkippedDeviceGroup[];
	app: {
		version: string;
		build: string;
	};
	macOS: string;
	bridge: string;
	accessories: number;
	paired: boolean;
	keepsMacAwake: boolean;
	devices: DiagnosticDevice[];
	devicesWithoutSpecs: DiagnosticMissingSpecDevice[];
}

export interface ValidatedDiagnosticReport {
	payload: DiagnosticReportPayload;
	appVersion: string;
	build: string;
	macOS: string;
	language: "-";
	bridgeStatus: string;
	paired: boolean;
	accessories: number;
	deviceCount: number;
	offlineCount: number;
	missingSpecCount: number;
	failureCount: number;
	modelsSummary: string;
	feedbackCategory: FeedbackCategory | "";
	feedbackMessage: string;
	followUp?: DiagnosticFollowUp;
	canonicalJson: string;
}

export const MAX_DIAGNOSTIC_BODY_BYTES = 256 * 1024;
export const MAX_FEEDBACK_MESSAGE_CHARS = 500;

export const CODE_ALPHABET = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const VERSION_TAG_RE = /^[0-9A-Za-z._+-]{1,32}$/;

export function normalizeReportCode(input: string): string | null {
	const cleaned = input
		.trim()
		.toUpperCase()
		.replace(/[\s-]+/g, "");
	const body = cleaned.startsWith("MJ") ? cleaned.slice(2) : cleaned;
	if (!/^[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{8}$/.test(body)) {
		return null;
	}
	return `MJ-${body.slice(0, 4)}-${body.slice(4, 8)}`;
}

const MODEL_RE = /^[A-Za-z0-9._-]{1,96}$/;
const ORDINAL_DEVICE_ID_RE = /^device-[0-9]{1,4}$/;
const FINDING_CODE_RE = /^[A-Za-z0-9._:-]{1,80}$/;
const ENUM_TOKEN_RE = /^[A-Za-z0-9._-]{1,48}$/;
const ALLOWED_VALUE_KINDS = new Set<ReadingValueKind>([
	"bool",
	"number",
	"string",
	"array",
	"object",
	"null",
	"none",
]);
const ALLOWED_VALIDATION_REASONS = new Set<ValidationFailureReason>([
	"typeMismatch",
	"invalidBoolean",
	"nonFiniteNumber",
	"belowMinimum",
	"aboveMaximum",
	"unsupportedFormat",
]);
const ALLOWED_READ_METHODS = new Set<DiagnosticReadMethod>(["get_properties", "legacyMiio"]);
const ALLOWED_SUBNET_RELATIONS = new Set<DiagnosticSubnetRelation>([
	"sameSubnet",
	"differentSubnet",
	"noIPv4Interface",
]);
const ALLOWED_SPEC_ACCESS = new Set<DiagnosticSpecAccess>([
	"miot",
	"miotAndGatt",
	"gattOnly",
	"legacyMiio",
]);
const ALLOWED_ADDED_VIA = new Set<DiagnosticAddedVia>(["cloud", "manual"]);
const ALLOWED_DISCOVERY_OUTCOMES = new Set<DiagnosticDiscoveryOutcome>([
	"completed",
	"failed",
	"preview",
]);
const ALLOWED_COMMAND_SOURCES = new Set<DiagnosticCommandSource>(["mac", "appleHome"]);
const ALLOWED_COMMAND_OUTCOMES = new Set<DiagnosticCommandOutcome>([
	"prepared",
	"accepted",
	"confirmed",
	"failed",
]);

const FORBIDDEN_SECRET_PATTERNS: readonly RegExp[] = [
	/X-HM:\/\/[0-9A-Za-z]+/,
	/(?<![0-9A-Fa-f])[0-9A-Fa-f]{32}(?![0-9A-Fa-f])/,
	/(?<![0-9A-Fa-f:])(?:[0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}(?![0-9A-Fa-f:])/,
	/(?<![0-9A-Fa-f-])(?:[0-9A-Fa-f]{2}-){5}[0-9A-Fa-f]{2}(?![0-9A-Fa-f-])/,
	/(?<![0-9.])(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3}(?![0-9.])/,
	/\b(?:[0-9A-Fa-f]{1,4}:){7}[0-9A-Fa-f]{1,4}(?:%[0-9A-Za-z._-]+)?\b/,
	/(?<![0-9A-Fa-f:])(?:[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,5})?::[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,5}(?:%[0-9A-Za-z._-]+)?(?![0-9A-Fa-f:])/,
	/(?<![0-9A-Fa-f:])[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,6}::(?:%[0-9A-Za-z._-]+)?(?![0-9A-Fa-f:])/,
];

export function containsForbiddenSecret(value: string): boolean {
	return FORBIDDEN_SECRET_PATTERNS.some((pattern) => pattern.test(value));
}

const FEEDBACK_REDACTION_RULES: readonly [RegExp, string][] = [
	[/X-HM:\/\/[0-9A-Za-z]+/gi, "[redacted-setup-uri]"],
	[/(?<![0-9A-Fa-f])[0-9A-Fa-f]{32}(?![0-9A-Fa-f])/g, "[redacted-token]"],
	[/(?<![0-9A-Fa-f:])(?:[0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}(?![0-9A-Fa-f:])/g, "[redacted-mac]"],
	[/(?<![0-9A-Fa-f-])(?:[0-9A-Fa-f]{2}-){5}[0-9A-Fa-f]{2}(?![0-9A-Fa-f-])/g, "[redacted-mac]"],
	[
		/(?<![0-9.])(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3}(?![0-9.])/g,
		"[redacted-ip]",
	],
	[/\b(?:[0-9A-Fa-f]{1,4}:){7}[0-9A-Fa-f]{1,4}(?:%[0-9A-Za-z._-]+)?\b/g, "[redacted-ip]"],
	[
		/(?<![0-9A-Fa-f:])(?:[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,5})?::[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,5}(?:%[0-9A-Za-z._-]+)?(?![0-9A-Fa-f:])/g,
		"[redacted-ip]",
	],
	[
		/(?<![0-9A-Fa-f:])[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){0,6}::(?:%[0-9A-Za-z._-]+)?(?![0-9A-Fa-f:])/g,
		"[redacted-ip]",
	],
	[/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, "[redacted-email]"],
	[/(?<!\d)\d{3}-\d{2}-\d{3}(?!\d)/g, "[redacted-setup-code]"],
	[/(?<!\d)1[3-9]\d[\s-]\d{4}[\s-]\d{4}(?!\d)/g, "[redacted-number]"],
	[/(?<!\d)\d{8,}(?!\d)/g, "[redacted-id]"],
];

export function sanitizeFeedbackMessage(raw: string): string {
	let filtered = "";
	for (const ch of raw.replace(/\r\n?/g, "\n").replace(/\t/g, " ")) {
		const code = ch.charCodeAt(0);
		if (code === 10 || (code >= 32 && code !== 127)) {
			filtered += ch;
		}
	}
	const normalized = filtered.replace(/\n{3,}/g, "\n\n").trim();

	if (
		normalized.length > MAX_FEEDBACK_MESSAGE_CHARS * 3 ||
		Array.from(normalized).length > MAX_FEEDBACK_MESSAGE_CHARS
	) {
		throw new HttpError(400, `feedback.message exceeds ${MAX_FEEDBACK_MESSAGE_CHARS} characters`);
	}

	let current = normalized;
	for (const [pattern, replacement] of FEEDBACK_REDACTION_RULES) {
		current = current.replace(pattern, replacement);
	}

	if (containsForbiddenSecret(current)) {
		throw new HttpError(400, "feedback.message contains unredacted address or credential data");
	}
	return current;
}

export async function readBoundedJsonBody(
	request: Request,
	maxBytes: number = MAX_DIAGNOSTIC_BODY_BYTES,
): Promise<unknown> {
	if (request.headers.has("content-encoding")) {
		throw new HttpError(415, "compressed request bodies are not accepted");
	}
	const contentType = request.headers.get("content-type") ?? "";
	const mediaType = contentType.split(";")[0]?.trim().toLowerCase();
	if (mediaType !== "application/json") {
		throw new HttpError(415, "content-type must be application/json");
	}
	const declaredLength = request.headers.get("content-length");
	if (declaredLength !== null) {
		const parsed = Number(declaredLength);
		if (Number.isFinite(parsed) && parsed > maxBytes) {
			throw new HttpError(413, `payload exceeds ${maxBytes} bytes`);
		}
	}
	if (!request.body) {
		throw new HttpError(400, "empty request body");
	}

	const reader = request.body.getReader();
	const chunks: Uint8Array[] = [];
	let totalBytes = 0;

	try {
		while (true) {
			const { done, value } = await reader.read();
			if (done) break;
			totalBytes += value.byteLength;
			if (totalBytes > maxBytes) {
				await reader.cancel();
				throw new HttpError(413, `payload exceeds ${maxBytes} bytes`);
			}
			chunks.push(value);
		}
	} finally {
		reader.releaseLock();
	}

	if (totalBytes === 0) {
		throw new HttpError(400, "empty request body");
	}

	const combined = new Uint8Array(totalBytes);
	let offset = 0;
	for (const chunk of chunks) {
		combined.set(chunk, offset);
		offset += chunk.byteLength;
	}

	let text: string;
	try {
		text = new TextDecoder("utf-8", {
			fatal: true,
			ignoreBOM: false,
		}).decode(combined);
	} catch {
		throw new HttpError(400, "request body must be valid UTF-8");
	}

	try {
		return JSON.parse(text);
	} catch {
		throw new HttpError(400, "invalid JSON payload");
	}
}

function asRecord(value: unknown, path: string): Record<string, unknown> {
	if (typeof value !== "object" || value === null || Array.isArray(value)) {
		throw new HttpError(400, `${path} must be an object`);
	}
	return value as Record<string, unknown>;
}

function assertAllowedKeys(
	obj: Record<string, unknown>,
	allowed: ReadonlySet<string>,
	path: string,
): void {
	for (const key of Object.keys(obj)) {
		if (!allowed.has(key)) {
			throw new HttpError(400, `unexpected field ${path}.${key}`);
		}
	}
}

function expectString(value: unknown, path: string, maxLength: number, allowEmpty = false): string {
	if (typeof value !== "string") {
		throw new HttpError(400, `${path} must be a string`);
	}
	if (!allowEmpty && value.trim().length === 0) {
		throw new HttpError(400, `${path} must not be empty`);
	}
	if (value.length > maxLength) {
		throw new HttpError(400, `${path} exceeds ${maxLength} characters`);
	}
	if (containsForbiddenSecret(value)) {
		throw new HttpError(400, `${path} contains unredacted address or credential data`);
	}
	return value;
}

function expectOptionalString(value: unknown, path: string, maxLength: number): string | undefined {
	if (value === undefined || value === null) return undefined;
	return expectString(value, path, maxLength, true);
}

function expectBoolean(value: unknown, path: string): boolean {
	if (typeof value !== "boolean") {
		throw new HttpError(400, `${path} must be a boolean`);
	}
	return value;
}

function expectOptionalBoolean(value: unknown, path: string): boolean | undefined {
	if (value === undefined || value === null) return undefined;
	return expectBoolean(value, path);
}

function expectInt(value: unknown, path: string, min: number, max: number): number {
	if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min || value > max) {
		throw new HttpError(400, `${path} must be an integer between ${min} and ${max}`);
	}
	return value;
}

function expectOptionalInt(
	value: unknown,
	path: string,
	min: number,
	max: number,
): number | undefined {
	if (value === undefined || value === null) return undefined;
	return expectInt(value, path, min, max);
}

const TOP_KEYS = new Set([
	"schema",
	"platform",
	"feedback",
	"followUp",
	"findings",
	"network",
	"lanDiscovery",
	"homeKit",
	"skippedDevices",
	"app",
	"macOS",
	"bridge",
	"accessories",
	"paired",
	"keepsMacAwake",
	"devices",
	"devicesWithoutSpecs",
]);

const NETWORK_KEYS = new Set([
	"ipv4Interfaces",
	"utunActive",
	"multipleDeviceSubnets",
	"duplicateHostCount",
]);

const LAN_DISCOVERY_KEYS = new Set([
	"outcome",
	"respondingCount",
	"matchedCount",
	"addressChangedCount",
	"failureKind",
]);

const HOMEKIT_SUMMARY_KEYS = new Set([
	"bonjourSelfVisible",
	"controllerCount",
	"recentTCPConnections",
	"failedRequests",
]);

const SKIPPED_DEVICE_KEYS = new Set(["model", "reason", "count"]);

const PROTOCOL_KEYS = new Set(["specAccess", "cloudPid", "addedVia"]);

const FEEDBACK_KEYS = new Set(["category", "message"]);

const FOLLOW_UP_KEYS = new Set([
	"parentCode",
	"outcome",
	"previousAppVersion",
	"previousFindings",
	"resolvedFindings",
]);

const ALLOWED_FEEDBACK_CATEGORIES = new Set<FeedbackCategory>([
	"pairing",
	"offline",
	"control",
	"status",
	"other",
]);

const ALLOWED_FOLLOW_UP_OUTCOMES = new Set<FollowUpOutcome>([
	"still_reproducing",
	"verified_fixed",
]);

const ALLOWED_PLATFORMS = new Set<ClientPlatform>(["macos", "windows", "linux", "nas"]);

const APP_KEYS = new Set(["version", "build"]);

// Custom device names, room names, and per-device activity timestamps are strictly prohibited.
const DEVICE_KEYS = new Set([
	"id",
	"model",
	"health",
	"homeIncluded",
	"homeKitSupported",
	"specType",
	"protocol",
	"findings",
	"readableCount",
	"unreadCount",
	"offlineReadFailureCount",
	"lastError",
	"retryFailures",
	"isProbing",
	"lan",
	"home",
	"recentCommands",
	"readings",
	"homeKitReadFailures",
]);

const LAN_KEYS = new Set([
	"readMethod",
	"firmware",
	"probeFailure",
	"discoveryMatched",
	"subnetRelation",
	"reads",
	"failures",
	"timeouts",
	"batchLimit",
	"suppressedProperties",
	"backoffSeconds",
]);

// Service/accessory custom names and live characteristic values are strictly prohibited.
const HOME_KEYS = new Set(["services", "excludedCount", "omittedCount"]);
const HOME_SERVICE_KEYS = new Set(["type", "primary", "sources"]);

// Raw command payloads, arguments, values, and timestamps are strictly prohibited.
const COMMAND_KEYS = new Set(["source", "capability", "outcome", "errorCode"]);

// Raw sensor/control values and timestamps are strictly prohibited; only `valueKind` is accepted.
const READING_KEYS = new Set(["id", "name", "valueKind", "code", "error", "validationReason"]);

const FAILURE_KEYS = new Set(["service", "characteristic", "source", "status"]);

const MISSING_SPEC_KEYS = new Set([
	"id",
	"model",
	"specType",
	"cloudPid",
	"addedVia",
	"discoveryMatched",
	"probeFailure",
	"subnetRelation",
]);

function expectOptionalSubnetRelation(
	value: unknown,
	path: string,
): DiagnosticSubnetRelation | undefined {
	if (value === undefined || value === null) return undefined;
	const candidate = expectString(value, path, 32) as DiagnosticSubnetRelation;
	if (!ALLOWED_SUBNET_RELATIONS.has(candidate)) {
		throw new HttpError(400, `${path} is invalid`);
	}
	return candidate;
}

function expectOptionalAddedVia(value: unknown, path: string): DiagnosticAddedVia | undefined {
	if (value === undefined || value === null) return undefined;
	const candidate = expectString(value, path, 16) as DiagnosticAddedVia;
	if (!ALLOWED_ADDED_VIA.has(candidate)) {
		throw new HttpError(400, `${path} is invalid`);
	}
	return candidate;
}

function validateDeviceProtocol(raw: unknown, path: string): DiagnosticDeviceProtocol | undefined {
	if (raw === undefined || raw === null) return undefined;
	const obj = asRecord(raw, path);
	assertAllowedKeys(obj, PROTOCOL_KEYS, path);
	const specAccess = expectString(obj.specAccess, `${path}.specAccess`, 32) as DiagnosticSpecAccess;
	if (!ALLOWED_SPEC_ACCESS.has(specAccess)) {
		throw new HttpError(400, `${path}.specAccess is invalid`);
	}
	const cloudPid = expectOptionalInt(obj.cloudPid, `${path}.cloudPid`, 0, 65535);
	const addedVia = expectOptionalAddedVia(obj.addedVia, `${path}.addedVia`);
	return {
		specAccess,
		...(cloudPid !== undefined ? { cloudPid } : {}),
		...(addedVia !== undefined ? { addedVia } : {}),
	};
}

function validateNetworkSummary(raw: unknown, path: string): DiagnosticNetworkSummary | undefined {
	if (raw === undefined || raw === null) return undefined;
	const obj = asRecord(raw, path);
	assertAllowedKeys(obj, NETWORK_KEYS, path);
	return {
		ipv4Interfaces: expectInt(obj.ipv4Interfaces, `${path}.ipv4Interfaces`, 0, 64),
		utunActive: expectBoolean(obj.utunActive, `${path}.utunActive`),
		multipleDeviceSubnets: expectBoolean(
			obj.multipleDeviceSubnets,
			`${path}.multipleDeviceSubnets`,
		),
		duplicateHostCount: expectInt(obj.duplicateHostCount, `${path}.duplicateHostCount`, 0, 500),
	};
}

function validateLanDiscovery(raw: unknown, path: string): DiagnosticLanDiscovery | undefined {
	if (raw === undefined || raw === null) return undefined;
	const obj = asRecord(raw, path);
	assertAllowedKeys(obj, LAN_DISCOVERY_KEYS, path);
	const outcome = expectString(obj.outcome, `${path}.outcome`, 24) as DiagnosticDiscoveryOutcome;
	if (!ALLOWED_DISCOVERY_OUTCOMES.has(outcome)) {
		throw new HttpError(400, `${path}.outcome is invalid`);
	}
	const respondingCount = expectOptionalInt(
		obj.respondingCount,
		`${path}.respondingCount`,
		0,
		5000,
	);
	const matchedCount = expectOptionalInt(obj.matchedCount, `${path}.matchedCount`, 0, 5000);
	const addressChangedCount = expectOptionalInt(
		obj.addressChangedCount,
		`${path}.addressChangedCount`,
		0,
		5000,
	);
	let failureKind: string | undefined;
	if (obj.failureKind !== undefined && obj.failureKind !== null) {
		const candidate = expectString(obj.failureKind, `${path}.failureKind`, 48);
		if (!ENUM_TOKEN_RE.test(candidate)) {
			throw new HttpError(400, `${path}.failureKind must be an enum identifier`);
		}
		failureKind = candidate;
	}
	return {
		outcome,
		...(respondingCount !== undefined ? { respondingCount } : {}),
		...(matchedCount !== undefined ? { matchedCount } : {}),
		...(addressChangedCount !== undefined ? { addressChangedCount } : {}),
		...(failureKind !== undefined ? { failureKind } : {}),
	};
}

function validateHomeKitSummary(raw: unknown, path: string): DiagnosticHomeKitSummary | undefined {
	if (raw === undefined || raw === null) return undefined;
	const obj = asRecord(raw, path);
	assertAllowedKeys(obj, HOMEKIT_SUMMARY_KEYS, path);
	const bonjourSelfVisible = expectOptionalBoolean(
		obj.bonjourSelfVisible,
		`${path}.bonjourSelfVisible`,
	);
	const controllerCount = expectOptionalInt(obj.controllerCount, `${path}.controllerCount`, 0, 200);
	const recentTCPConnections = expectInt(
		obj.recentTCPConnections,
		`${path}.recentTCPConnections`,
		0,
		10_000,
	);
	const failedRequests = expectInt(obj.failedRequests, `${path}.failedRequests`, 0, 10_000);
	return {
		...(bonjourSelfVisible !== undefined ? { bonjourSelfVisible } : {}),
		...(controllerCount !== undefined ? { controllerCount } : {}),
		recentTCPConnections,
		failedRequests,
	};
}

function validateSkippedDevices(
	raw: unknown,
	path: string,
): DiagnosticSkippedDeviceGroup[] | undefined {
	if (raw === undefined || raw === null) return undefined;
	if (!Array.isArray(raw) || raw.length > 100) {
		throw new HttpError(400, `${path} must be an array of at most 100 items`);
	}
	const rows = raw.map((item, idx) => {
		const itemPath = `${path}[${idx}]`;
		const obj = asRecord(item, itemPath);
		assertAllowedKeys(obj, SKIPPED_DEVICE_KEYS, itemPath);
		const model = expectString(obj.model, `${itemPath}.model`, 96);
		if (!MODEL_RE.test(model)) {
			throw new HttpError(400, `${itemPath}.model has invalid format`);
		}
		const reason = expectString(obj.reason, `${itemPath}.reason`, 48);
		if (!ENUM_TOKEN_RE.test(reason)) {
			throw new HttpError(400, `${itemPath}.reason must be an enum identifier`);
		}
		const count = expectInt(obj.count, `${itemPath}.count`, 1, 5000);
		return { model, reason, count };
	});
	return rows.length > 0 ? rows : undefined;
}

function validateDeviceLan(raw: unknown, path: string): DiagnosticDeviceLan | undefined {
	if (raw === undefined || raw === null) return undefined;
	const obj = asRecord(raw, path);
	assertAllowedKeys(obj, LAN_KEYS, path);

	let readMethod: DiagnosticReadMethod | undefined;
	if (obj.readMethod !== undefined && obj.readMethod !== null) {
		const candidate = expectString(
			obj.readMethod,
			`${path}.readMethod`,
			32,
		) as DiagnosticReadMethod;
		if (!ALLOWED_READ_METHODS.has(candidate)) {
			throw new HttpError(400, `${path}.readMethod is invalid`);
		}
		readMethod = candidate;
	}
	const firmware = expectOptionalString(obj.firmware, `${path}.firmware`, 64);
	let probeFailure: string | undefined;
	if (obj.probeFailure !== undefined && obj.probeFailure !== null) {
		const candidate = expectString(obj.probeFailure, `${path}.probeFailure`, 48);
		if (!ENUM_TOKEN_RE.test(candidate)) {
			throw new HttpError(400, `${path}.probeFailure must be an enum identifier`);
		}
		probeFailure = candidate;
	}
	const discoveryMatched = expectOptionalBoolean(obj.discoveryMatched, `${path}.discoveryMatched`);
	const subnetRelation = expectOptionalSubnetRelation(obj.subnetRelation, `${path}.subnetRelation`);
	const reads = expectOptionalInt(obj.reads, `${path}.reads`, 0, 10_000_000);
	const failures = expectOptionalInt(obj.failures, `${path}.failures`, 0, 10_000_000);
	const timeouts = expectOptionalInt(obj.timeouts, `${path}.timeouts`, 0, 10_000_000);
	const batchLimit = expectOptionalInt(obj.batchLimit, `${path}.batchLimit`, 1, 64);
	const suppressedProperties = expectOptionalInt(
		obj.suppressedProperties,
		`${path}.suppressedProperties`,
		0,
		500,
	);
	const backoffSeconds = expectOptionalInt(obj.backoffSeconds, `${path}.backoffSeconds`, 0, 86_400);

	return {
		...(readMethod !== undefined ? { readMethod } : {}),
		...(firmware !== undefined && firmware !== "" ? { firmware } : {}),
		...(probeFailure !== undefined ? { probeFailure } : {}),
		...(discoveryMatched !== undefined ? { discoveryMatched } : {}),
		...(subnetRelation !== undefined ? { subnetRelation } : {}),
		...(reads !== undefined ? { reads } : {}),
		...(failures !== undefined ? { failures } : {}),
		...(timeouts !== undefined ? { timeouts } : {}),
		...(batchLimit !== undefined ? { batchLimit } : {}),
		...(suppressedProperties !== undefined ? { suppressedProperties } : {}),
		...(backoffSeconds !== undefined ? { backoffSeconds } : {}),
	};
}

function validateDeviceHome(raw: unknown, path: string): DiagnosticDeviceHome | undefined {
	if (raw === undefined || raw === null) return undefined;
	const obj = asRecord(raw, path);
	assertAllowedKeys(obj, HOME_KEYS, path);

	if (!Array.isArray(obj.services) || obj.services.length > 100) {
		throw new HttpError(400, `${path}.services must be an array of at most 100 items`);
	}
	const services: DiagnosticHomeService[] = obj.services.map((s, sIdx) => {
		const sPath = `${path}.services[${sIdx}]`;
		const sObj = asRecord(s, sPath);
		assertAllowedKeys(sObj, HOME_SERVICE_KEYS, sPath);
		const type = expectString(sObj.type, `${sPath}.type`, 48);
		const primary = expectBoolean(sObj.primary, `${sPath}.primary`);
		if (!Array.isArray(sObj.sources) || sObj.sources.length > 32) {
			throw new HttpError(400, `${sPath}.sources must be an array of at most 32 items`);
		}
		const sources = sObj.sources.map((src, srcIdx) =>
			expectString(src, `${sPath}.sources[${srcIdx}]`, 96),
		);
		return { type, primary, sources };
	});

	const excludedCount = expectOptionalInt(obj.excludedCount, `${path}.excludedCount`, 0, 200);
	const omittedCount = expectOptionalInt(obj.omittedCount, `${path}.omittedCount`, 0, 500);
	return {
		services,
		...(excludedCount !== undefined ? { excludedCount } : {}),
		...(omittedCount !== undefined ? { omittedCount } : {}),
	};
}

function validateRecentCommands(
	raw: unknown,
	path: string,
): DiagnosticCommandSummary[] | undefined {
	if (raw === undefined || raw === null) return undefined;
	if (!Array.isArray(raw) || raw.length > 15) {
		throw new HttpError(400, `${path} must be an array of at most 15 items`);
	}
	return raw.map((item, idx) => {
		const cPath = `${path}[${idx}]`;
		const cObj = asRecord(item, cPath);
		assertAllowedKeys(cObj, COMMAND_KEYS, cPath);
		const source = expectString(cObj.source, `${cPath}.source`, 16) as DiagnosticCommandSource;
		if (!ALLOWED_COMMAND_SOURCES.has(source)) {
			throw new HttpError(400, `${cPath}.source is invalid`);
		}
		const capability = expectString(cObj.capability, `${cPath}.capability`, 64);
		const outcome = expectString(cObj.outcome, `${cPath}.outcome`, 16) as DiagnosticCommandOutcome;
		if (!ALLOWED_COMMAND_OUTCOMES.has(outcome)) {
			throw new HttpError(400, `${cPath}.outcome is invalid`);
		}
		const errorCode = expectOptionalString(cObj.errorCode, `${cPath}.errorCode`, 128);
		return {
			source,
			capability,
			outcome,
			...(errorCode !== undefined && errorCode !== "" ? { errorCode } : {}),
		};
	});
}

function validateFindingCodeList(raw: unknown, path: string, maxItems = 32): string[] | undefined {
	if (raw === undefined || raw === null) return undefined;
	if (!Array.isArray(raw) || raw.length > maxItems) {
		throw new HttpError(400, `${path} must be an array of at most ${maxItems} items`);
	}
	const seen = new Set<string>();
	const normalized: string[] = [];
	for (let idx = 0; idx < raw.length; idx++) {
		const code = expectString(raw[idx], `${path}[${idx}]`, 80);
		if (!FINDING_CODE_RE.test(code)) {
			throw new HttpError(400, `${path}[${idx}] must be a diagnostic enum code`);
		}
		if (!seen.has(code)) {
			seen.add(code);
			normalized.push(code);
		}
	}
	return normalized.length > 0 ? normalized : undefined;
}

function validateFollowUp(raw: unknown, path: string): DiagnosticFollowUp | undefined {
	if (raw === undefined || raw === null) return undefined;
	const obj = asRecord(raw, path);
	assertAllowedKeys(obj, FOLLOW_UP_KEYS, path);

	const rawParent = expectString(obj.parentCode, `${path}.parentCode`, 32);
	const parentCode = normalizeReportCode(rawParent);
	if (!parentCode) {
		throw new HttpError(400, `${path}.parentCode must be a valid MJ-XXXX-XXXX code`);
	}

	const outcome = expectString(obj.outcome, `${path}.outcome`, 32) as FollowUpOutcome;
	if (!ALLOWED_FOLLOW_UP_OUTCOMES.has(outcome)) {
		throw new HttpError(400, `${path}.outcome must be still_reproducing or verified_fixed`);
	}

	let previousAppVersion: string | undefined;
	if (
		obj.previousAppVersion !== undefined &&
		obj.previousAppVersion !== null &&
		obj.previousAppVersion !== ""
	) {
		const rawVer = expectString(obj.previousAppVersion, `${path}.previousAppVersion`, 32).trim();
		if (!VERSION_TAG_RE.test(rawVer)) {
			throw new HttpError(400, `${path}.previousAppVersion has invalid version format`);
		}
		previousAppVersion = rawVer;
	}

	const previousFindings = validateFindingCodeList(
		obj.previousFindings,
		`${path}.previousFindings`,
	);
	const resolvedFindings = validateFindingCodeList(
		obj.resolvedFindings,
		`${path}.resolvedFindings`,
	);

	return {
		parentCode,
		outcome,
		...(previousAppVersion !== undefined ? { previousAppVersion } : {}),
		...(previousFindings !== undefined ? { previousFindings } : {}),
		...(resolvedFindings !== undefined ? { resolvedFindings } : {}),
	};
}

export function validateDiagnosticPayload(raw: unknown): ValidatedDiagnosticReport {
	const root = asRecord(raw, "root");
	assertAllowedKeys(root, TOP_KEYS, "root");

	if (root.schema !== 2) {
		throw new HttpError(400, "unsupported schema version (privacy-minimized schema 2 required)");
	}

	let platform: ClientPlatform = "macos";
	if (root.platform !== undefined && root.platform !== null) {
		const rawPlatform = expectString(root.platform, "platform", 16) as ClientPlatform;
		if (!ALLOWED_PLATFORMS.has(rawPlatform)) {
			throw new HttpError(400, "platform must be macos, windows, linux, or nas");
		}
		platform = rawPlatform;
	}

	let feedbackCategory: FeedbackCategory | "" = "";
	let feedbackMessage = "";
	let feedbackPayload: DiagnosticFeedback | undefined;
	if (root.feedback !== undefined && root.feedback !== null) {
		const fbObj = asRecord(root.feedback, "feedback");
		assertAllowedKeys(fbObj, FEEDBACK_KEYS, "feedback");
		if (fbObj.category !== undefined && fbObj.category !== null && fbObj.category !== "") {
			const rawCategory = expectString(fbObj.category, "feedback.category", 32) as FeedbackCategory;
			if (!ALLOWED_FEEDBACK_CATEGORIES.has(rawCategory)) {
				throw new HttpError(
					400,
					"feedback.category must be pairing, offline, control, status, or other",
				);
			}
			feedbackCategory = rawCategory;
		}
		if (fbObj.message !== undefined && fbObj.message !== null) {
			if (typeof fbObj.message !== "string") {
				throw new HttpError(400, "feedback.message must be a string");
			}
			feedbackMessage = sanitizeFeedbackMessage(fbObj.message);
		}
		if (feedbackCategory !== "" || feedbackMessage !== "") {
			feedbackPayload = {
				...(feedbackCategory !== "" ? { category: feedbackCategory } : {}),
				...(feedbackMessage !== "" ? { message: feedbackMessage } : {}),
			};
		}
	}

	const followUpPayload = validateFollowUp(root.followUp, "followUp");

	const findings = validateFindingCodeList(root.findings, "findings");

	const network = validateNetworkSummary(root.network, "network");
	const lanDiscovery = validateLanDiscovery(root.lanDiscovery, "lanDiscovery");
	const homeKit = validateHomeKitSummary(root.homeKit, "homeKit");
	const skippedDevices = validateSkippedDevices(root.skippedDevices, "skippedDevices");

	const appObj = asRecord(root.app, "app");
	assertAllowedKeys(appObj, APP_KEYS, "app");
	const appVersion = expectString(appObj.version, "app.version", 32, true);
	const build = expectString(appObj.build, "app.build", 32, true);

	const macOS = expectString(root.macOS, "macOS", 32);
	if (!/^[0-9]{1,5}(?:\.[0-9]{1,6}){1,3}$/.test(macOS)) {
		throw new HttpError(400, "macOS must be a coarse numeric version");
	}

	const bridgeStatus = expectString(root.bridge, "bridge", 160);
	const accessories = expectInt(root.accessories, "accessories", 0, 500);
	const paired = expectBoolean(root.paired, "paired");
	const keepsMacAwake = expectBoolean(root.keepsMacAwake, "keepsMacAwake");

	if (!Array.isArray(root.devices) || root.devices.length > 200) {
		throw new HttpError(400, "devices must be an array of at most 200 entries");
	}
	if (!Array.isArray(root.devicesWithoutSpecs) || root.devicesWithoutSpecs.length > 200) {
		throw new HttpError(400, "devicesWithoutSpecs must be an array of at most 200 entries");
	}

	let offlineCount = 0;
	let failureCount = 0;
	const modelCounts = new Map<string, number>();

	const devices: DiagnosticDevice[] = root.devices.map((item, idx) => {
		const path = `devices[${idx}]`;
		const obj = asRecord(item, path);
		assertAllowedKeys(obj, DEVICE_KEYS, path);

		const id = expectString(obj.id, `${path}.id`, 32);
		if (!ORDINAL_DEVICE_ID_RE.test(id)) {
			throw new HttpError(400, `${path}.id must be an anonymized ordinal identifier`);
		}
		const model = expectString(obj.model, `${path}.model`, 96);
		if (!MODEL_RE.test(model)) {
			throw new HttpError(400, `${path}.model has invalid format`);
		}
		const health = expectString(obj.health, `${path}.health`, 64);
		if (health !== "online") {
			offlineCount += 1;
		}
		modelCounts.set(model, (modelCounts.get(model) ?? 0) + 1);

		const homeIncluded = expectBoolean(obj.homeIncluded, `${path}.homeIncluded`);
		const homeKitSupported = expectBoolean(obj.homeKitSupported, `${path}.homeKitSupported`);
		const specType = expectOptionalString(obj.specType, `${path}.specType`, 200);
		const deviceProtocol = validateDeviceProtocol(obj.protocol, `${path}.protocol`);
		let deviceFindings: string[] | undefined;
		if (obj.findings !== undefined && obj.findings !== null) {
			if (!Array.isArray(obj.findings) || obj.findings.length > 16) {
				throw new HttpError(400, `${path}.findings must be an array of at most 16 items`);
			}
			const normalized = obj.findings.map((f, fIdx) => {
				const code = expectString(f, `${path}.findings[${fIdx}]`, 80);
				if (!FINDING_CODE_RE.test(code)) {
					throw new HttpError(400, `${path}.findings[${fIdx}] must be a diagnostic enum code`);
				}
				return code;
			});
			if (normalized.length > 0) {
				deviceFindings = normalized;
			}
		}
		const readableCount = expectOptionalInt(obj.readableCount, `${path}.readableCount`, 0, 1000);
		const unreadCount = expectOptionalInt(obj.unreadCount, `${path}.unreadCount`, 0, 1000);
		const offlineReadFailureCount = expectOptionalInt(
			obj.offlineReadFailureCount,
			`${path}.offlineReadFailureCount`,
			0,
			1000,
		);
		const lastError = expectOptionalString(obj.lastError, `${path}.lastError`, 512);
		const retryFailures = expectOptionalInt(
			obj.retryFailures,
			`${path}.retryFailures`,
			0,
			1_000_000,
		);
		const isProbing = expectOptionalBoolean(obj.isProbing, `${path}.isProbing`);

		const lan = validateDeviceLan(obj.lan, `${path}.lan`);
		const home = validateDeviceHome(obj.home, `${path}.home`);
		const recentCommands = validateRecentCommands(obj.recentCommands, `${path}.recentCommands`);

		if (!Array.isArray(obj.readings) || obj.readings.length > 120) {
			throw new HttpError(400, `${path}.readings must be an array of at most 120 items`);
		}
		const readings: DiagnosticReading[] = obj.readings.map((r, rIdx) => {
			const rPath = `${path}.readings[${rIdx}]`;
			const rObj = asRecord(r, rPath);
			assertAllowedKeys(rObj, READING_KEYS, rPath);
			const valueKindRaw = expectString(
				rObj.valueKind,
				`${rPath}.valueKind`,
				16,
			) as ReadingValueKind;
			if (!ALLOWED_VALUE_KINDS.has(valueKindRaw)) {
				throw new HttpError(400, `${rPath}.valueKind is invalid`);
			}
			const code = expectOptionalInt(rObj.code, `${rPath}.code`, -1_000_000, 1_000_000);
			const error = expectOptionalString(rObj.error, `${rPath}.error`, 512);
			let validationReason: ValidationFailureReason | undefined;
			if (rObj.validationReason !== undefined && rObj.validationReason !== null) {
				const reasonRaw = expectString(
					rObj.validationReason,
					`${rPath}.validationReason`,
					32,
				) as ValidationFailureReason;
				if (!ALLOWED_VALIDATION_REASONS.has(reasonRaw)) {
					throw new HttpError(400, `${rPath}.validationReason is invalid`);
				}
				validationReason = reasonRaw;
			}
			return {
				id: expectString(rObj.id, `${rPath}.id`, 64),
				name: expectString(rObj.name, `${rPath}.name`, 128, true),
				valueKind: valueKindRaw,
				...(code !== undefined ? { code } : {}),
				...(error !== undefined ? { error } : {}),
				...(validationReason !== undefined ? { validationReason } : {}),
			};
		});

		if (!Array.isArray(obj.homeKitReadFailures) || obj.homeKitReadFailures.length > 60) {
			throw new HttpError(400, `${path}.homeKitReadFailures must be an array of at most 60 items`);
		}
		const homeKitReadFailures: DiagnosticReadFailure[] = obj.homeKitReadFailures.map((f, fIdx) => {
			const fPath = `${path}.homeKitReadFailures[${fIdx}]`;
			const fObj = asRecord(f, fPath);
			assertAllowedKeys(fObj, FAILURE_KEYS, fPath);
			return {
				service: expectString(fObj.service, `${fPath}.service`, 64),
				characteristic: expectString(fObj.characteristic, `${fPath}.characteristic`, 64),
				source: expectString(fObj.source, `${fPath}.source`, 128),
				status: expectInt(fObj.status, `${fPath}.status`, -1_000_000, 1_000_000),
			};
		});
		failureCount += homeKitReadFailures.length + (offlineReadFailureCount ?? 0);

		return {
			id,
			model,
			health,
			homeIncluded,
			homeKitSupported,
			...(specType !== undefined ? { specType } : {}),
			...(deviceProtocol !== undefined ? { protocol: deviceProtocol } : {}),
			...(deviceFindings !== undefined ? { findings: deviceFindings } : {}),
			...(readableCount !== undefined ? { readableCount } : {}),
			...(unreadCount !== undefined ? { unreadCount } : {}),
			...(offlineReadFailureCount !== undefined && offlineReadFailureCount > 0
				? { offlineReadFailureCount }
				: {}),
			...(lastError !== undefined ? { lastError } : {}),
			...(retryFailures !== undefined ? { retryFailures } : {}),
			...(isProbing !== undefined ? { isProbing } : {}),
			...(lan !== undefined && Object.keys(lan).length > 0 ? { lan } : {}),
			...(home !== undefined ? { home } : {}),
			...(recentCommands !== undefined && recentCommands.length > 0 ? { recentCommands } : {}),
			readings,
			homeKitReadFailures,
		};
	});

	const devicesWithoutSpecs: DiagnosticMissingSpecDevice[] = root.devicesWithoutSpecs.map(
		(item, idx) => {
			const path = `devicesWithoutSpecs[${idx}]`;
			const obj = asRecord(item, path);
			assertAllowedKeys(obj, MISSING_SPEC_KEYS, path);
			const id = expectString(obj.id, `${path}.id`, 32);
			if (!ORDINAL_DEVICE_ID_RE.test(id)) {
				throw new HttpError(400, `${path}.id must be an anonymized ordinal identifier`);
			}
			const model = expectString(obj.model, `${path}.model`, 96);
			if (!MODEL_RE.test(model)) {
				throw new HttpError(400, `${path}.model has invalid format`);
			}
			const specType = expectOptionalString(obj.specType, `${path}.specType`, 200);
			const cloudPid = expectOptionalInt(obj.cloudPid, `${path}.cloudPid`, 0, 65535);
			const addedVia = expectOptionalAddedVia(obj.addedVia, `${path}.addedVia`);
			const discoveryMatched = expectOptionalBoolean(
				obj.discoveryMatched,
				`${path}.discoveryMatched`,
			);
			let probeFailure: string | undefined;
			if (obj.probeFailure !== undefined && obj.probeFailure !== null) {
				const candidate = expectString(obj.probeFailure, `${path}.probeFailure`, 48);
				if (!ENUM_TOKEN_RE.test(candidate)) {
					throw new HttpError(400, `${path}.probeFailure must be an enum identifier`);
				}
				probeFailure = candidate;
			}
			const subnetRelation = expectOptionalSubnetRelation(
				obj.subnetRelation,
				`${path}.subnetRelation`,
			);
			modelCounts.set(model, (modelCounts.get(model) ?? 0) + 1);
			return {
				id,
				model,
				...(specType !== undefined ? { specType } : {}),
				...(cloudPid !== undefined ? { cloudPid } : {}),
				...(addedVia !== undefined ? { addedVia } : {}),
				...(discoveryMatched !== undefined ? { discoveryMatched } : {}),
				...(probeFailure !== undefined ? { probeFailure } : {}),
				...(subnetRelation !== undefined ? { subnetRelation } : {}),
			};
		},
	);

	const payload: DiagnosticReportPayload = {
		schema: 2,
		...(platform !== "macos" ? { platform } : {}),
		...(feedbackPayload !== undefined ? { feedback: feedbackPayload } : {}),
		...(followUpPayload !== undefined ? { followUp: followUpPayload } : {}),
		...(findings !== undefined ? { findings } : {}),
		...(network !== undefined ? { network } : {}),
		...(lanDiscovery !== undefined ? { lanDiscovery } : {}),
		...(homeKit !== undefined ? { homeKit } : {}),
		...(skippedDevices !== undefined ? { skippedDevices } : {}),
		app: { version: appVersion, build },
		macOS,
		bridge: bridgeStatus,
		accessories,
		paired,
		keepsMacAwake,
		devices,
		devicesWithoutSpecs,
	};

	const modelsSummary = Array.from(modelCounts.entries())
		.sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
		.slice(0, 8)
		.map(([model, count]) => (count > 1 ? `${model}×${count}` : model))
		.join(", ");

	const osSummary =
		platform === "windows"
			? `Windows ${macOS}`
			: platform === "linux"
				? `Linux ${macOS}`
				: platform === "nas"
					? `NAS ${macOS}`
					: macOS;

	return {
		payload,
		appVersion: appVersion || "unknown",
		build: build || "0",
		macOS: osSummary,
		language: "-",
		bridgeStatus,
		paired,
		accessories,
		deviceCount: devices.length + devicesWithoutSpecs.length,
		offlineCount,
		missingSpecCount: devicesWithoutSpecs.length,
		failureCount,
		modelsSummary,
		feedbackCategory,
		feedbackMessage,
		...(followUpPayload !== undefined ? { followUp: followUpPayload } : {}),
		canonicalJson: JSON.stringify(payload),
	};
}
