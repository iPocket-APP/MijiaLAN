const SESSION_TTL_MS = 7 * 24 * 60 * 60 * 1000;
const MIN_ADMIN_TOKEN_LENGTH = 24;

const encoder = new TextEncoder();

function toHex(bytes: Uint8Array): string {
	let out = "";
	for (const b of bytes) {
		out += b.toString(16).padStart(2, "0");
	}
	return out;
}

function fromHex(hex: string): Uint8Array | null {
	if (hex.length === 0 || hex.length % 2 !== 0 || !/^[0-9a-f]+$/i.test(hex)) {
		return null;
	}
	const out = new Uint8Array(hex.length / 2);
	for (let i = 0; i < out.length; i++) {
		out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
	}
	return out;
}

async function hmacSha256(keyText: string, message: string): Promise<Uint8Array> {
	const key = await crypto.subtle.importKey(
		"raw",
		encoder.encode(keyText),
		{ name: "HMAC", hash: "SHA-256" },
		false,
		["sign"],
	);
	const sig = await crypto.subtle.sign("HMAC", key, encoder.encode(message));
	return new Uint8Array(sig);
}

export function isAdminConfigured(secret: string | undefined): secret is string {
	return typeof secret === "string" && secret.trim().length >= MIN_ADMIN_TOKEN_LENGTH;
}

export async function verifyAdminToken(
	candidate: string,
	configuredSecret: string | undefined,
): Promise<boolean> {
	if (!isAdminConfigured(configuredSecret)) return false;
	const expectedSecret = configuredSecret.trim();
	const candidateTrimmed = candidate.trim();
	if (candidateTrimmed.length === 0) return false;

	const [left, right] = await Promise.all([
		hmacSha256("mijialan-diagnostics-admin-compare-v1", candidateTrimmed),
		hmacSha256("mijialan-diagnostics-admin-compare-v1", expectedSecret),
	]);
	return crypto.subtle.timingSafeEqual(left, right);
}

export async function issueSessionToken(
	configuredSecret: string,
	nowMs: number = Date.now(),
): Promise<string> {
	const exp = nowMs + SESSION_TTL_MS;
	const payload = `v1.${exp}`;
	const mac = await hmacSha256(configuredSecret.trim(), `admin-session:${payload}`);
	return `${payload}.${toHex(mac)}`;
}

export async function verifySessionToken(
	token: string,
	configuredSecret: string | undefined,
	nowMs: number = Date.now(),
): Promise<boolean> {
	if (!isAdminConfigured(configuredSecret)) return false;
	const parts = token.split(".");
	if (parts.length !== 3 || parts[0] !== "v1") return false;
	const exp = Number(parts[1]);
	if (!Number.isSafeInteger(exp) || exp <= nowMs) return false;

	const providedMac = fromHex(parts[2] ?? "");
	if (!providedMac || providedMac.byteLength !== 32) return false;

	const expectedMac = await hmacSha256(
		configuredSecret.trim(),
		`admin-session:v1.${exp}`,
	);
	return crypto.subtle.timingSafeEqual(providedMac, expectedMac);
}

export function cookieNameForUrl(url: URL): string {
	return url.protocol === "https:"
		? "__Host-mijialan_diag_admin"
		: "mijialan_diag_admin";
}

export function buildSessionCookie(url: URL, token: string): string {
	const name = cookieNameForUrl(url);
	const maxAge = Math.floor(SESSION_TTL_MS / 1000);
	const attributes = [
		`${name}=${token}`,
		"HttpOnly",
		"SameSite=Strict",
		"Path=/",
		`Max-Age=${maxAge}`,
	];
	if (url.protocol === "https:") {
		attributes.push("Secure");
	}
	return attributes.join("; ");
}

export function buildLogoutCookie(url: URL): string {
	const name = cookieNameForUrl(url);
	const attributes = [
		`${name}=`,
		"HttpOnly",
		"SameSite=Strict",
		"Path=/",
		"Max-Age=0",
	];
	if (url.protocol === "https:") {
		attributes.push("Secure");
	}
	return attributes.join("; ");
}

function readCookie(header: string | null, targetName: string): string | null {
	if (!header) return null;
	for (const part of header.split(";")) {
		const eqIdx = part.indexOf("=");
		if (eqIdx <= 0) continue;
		const name = part.slice(0, eqIdx).trim();
		if (name === targetName) {
			return part.slice(eqIdx + 1).trim();
		}
	}
	return null;
}

export async function isAuthorizedAdminRequest(
	request: Request,
	configuredSecret: string | undefined,
): Promise<boolean> {
	if (!isAdminConfigured(configuredSecret)) return false;

	const authHeader = request.headers.get("authorization");
	if (authHeader && authHeader.toLowerCase().startsWith("bearer ")) {
		const bearer = authHeader.slice(7).trim();
		return verifyAdminToken(bearer, configuredSecret);
	}

	const url = new URL(request.url);
	const cookieToken = readCookie(
		request.headers.get("cookie"),
		cookieNameForUrl(url),
	);
	if (!cookieToken) return false;
	return verifySessionToken(cookieToken, configuredSecret);
}

export function verifySameOriginMutation(request: Request): boolean {
	// Bearer API requests are not vulnerable to ambient browser cookie CSRF.
	const authHeader = request.headers.get("authorization");
	if (authHeader && authHeader.toLowerCase().startsWith("bearer ")) {
		return true;
	}

	const targetOrigin = new URL(request.url).origin;
	const secFetchSite = request.headers.get("sec-fetch-site");
	if (
		secFetchSite &&
		secFetchSite !== "same-origin" &&
		secFetchSite !== "none"
	) {
		return false;
	}

	const origin = request.headers.get("origin");
	if (origin && origin !== "null") {
		return origin === targetOrigin;
	}

	// Under `Referrer-Policy: no-referrer` (or privacy extensions), browsers serialize
	// same-origin HTML form POST `Origin` as `"null"` while still setting the
	// browser-controlled `Sec-Fetch-Site: same-origin` header.
	if (secFetchSite === "same-origin") {
		return true;
	}

	const referer = request.headers.get("referer");
	if (referer) {
		try {
			return new URL(referer).origin === targetOrigin;
		} catch {
			return false;
		}
	}

	return false;
}
