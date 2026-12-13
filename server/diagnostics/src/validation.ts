export class HttpError extends Error {
	readonly status: number;

	constructor(status: number, message: string) {
		super(message);
		this.status = status;
	}
}

export type ReadingValueKind = "bool" | "number" | "string" | "array" | "object" | "null" | "none";

export interface DiagnosticReading {
	id: string;
	name: string;
	valueKind: ReadingValueKind;
	code?: number;
	error?: string;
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
	lastError?: string;
	retryFailures?: number;
	isProbing?: boolean;
	readings: DiagnosticReading[];
	homeKitReadFailures: DiagnosticReadFailure[];
}

export interface DiagnosticMissingSpecDevice {
	id: string;
	model: string;
	specType?: string;
}

export type ClientPlatform = "macos" | "windows" | "linux" | "nas";

export type FeedbackCategory = "pairing" | "offline" | "control" | "status" | "other";

export interface DiagnosticFeedback {
	category?: FeedbackCategory;
	message?: string;
}

export interface DiagnosticReportPayload {
	schema: 2;
	platform?: ClientPlatform;
	feedback?: DiagnosticFeedback;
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
	canonicalJson: string;
}

export const MAX_DIAGNOSTIC_BODY_BYTES = 64 * 1024;
export const MAX_FEEDBACK_MESSAGE_CHARS = 500;

const MODEL_RE = /^[A-Za-z0-9._-]{1,96}$/;
const ORDINAL_DEVICE_ID_RE = /^device-[0-9]{1,4}$/;
const ALLOWED_VALUE_KINDS = new Set<ReadingValueKind>([
	"bool",
	"number",
	"string",
	"array",
	"object",
	"null",
	"none",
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
	"app",
	"macOS",
	"bridge",
	"accessories",
	"paired",
	"keepsMacAwake",
	"devices",
	"devicesWithoutSpecs",
]);

const FEEDBACK_KEYS = new Set(["category", "message"]);

const ALLOWED_FEEDBACK_CATEGORIES = new Set<FeedbackCategory>([
	"pairing",
	"offline",
	"control",
	"status",
	"other",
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
	"lastError",
	"retryFailures",
	"isProbing",
	"readings",
	"homeKitReadFailures",
]);

// Raw sensor/control values and timestamps are strictly prohibited; only `valueKind` is accepted.
const READING_KEYS = new Set(["id", "name", "valueKind", "code", "error"]);

const FAILURE_KEYS = new Set(["service", "characteristic", "source", "status"]);

const MISSING_SPEC_KEYS = new Set(["id", "model", "specType"]);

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
		const lastError = expectOptionalString(obj.lastError, `${path}.lastError`, 512);
		const retryFailures = expectOptionalInt(
			obj.retryFailures,
			`${path}.retryFailures`,
			0,
			1_000_000,
		);
		const isProbing = expectOptionalBoolean(obj.isProbing, `${path}.isProbing`);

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
			return {
				id: expectString(rObj.id, `${rPath}.id`, 64),
				name: expectString(rObj.name, `${rPath}.name`, 128, true),
				valueKind: valueKindRaw,
				...(code !== undefined ? { code } : {}),
				...(error !== undefined ? { error } : {}),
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
		failureCount += homeKitReadFailures.length;

		return {
			id,
			model,
			health,
			homeIncluded,
			homeKitSupported,
			...(specType !== undefined ? { specType } : {}),
			...(lastError !== undefined ? { lastError } : {}),
			...(retryFailures !== undefined ? { retryFailures } : {}),
			...(isProbing !== undefined ? { isProbing } : {}),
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
			modelCounts.set(model, (modelCounts.get(model) ?? 0) + 1);
			return {
				id,
				model,
				...(specType !== undefined ? { specType } : {}),
			};
		},
	);

	const payload: DiagnosticReportPayload = {
		schema: 2,
		...(platform !== "macos" ? { platform } : {}),
		...(feedbackPayload !== undefined ? { feedback: feedbackPayload } : {}),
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
		canonicalJson: JSON.stringify(payload),
	};
}
