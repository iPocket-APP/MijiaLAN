import { renderDashboardPage, renderLoginPage, renderReportDetailPage } from "./adminHtml.ts";
import {
	buildLogoutCookie,
	buildSessionCookie,
	isAdminConfigured,
	isAuthorizedAdminRequest,
	issueSessionToken,
	verifyAdminToken,
	verifySameOriginMutation,
} from "./auth.ts";
import {
	deleteReportByCode,
	getRelatedReports,
	getReportByCode,
	insertDiagnosticReport,
	listRecentReports,
	purgeExpiredReports,
	secondsUntilNextUtcMidnight,
} from "./store.ts";
import {
	type DiagnosticReportPayload,
	HttpError,
	readBoundedJsonBody,
	validateDiagnosticPayload,
} from "./validation.ts";

const COMMON_SECURITY_HEADERS: Readonly<Record<string, string>> = {
	"X-Content-Type-Options": "nosniff",
	"Referrer-Policy": "same-origin",
	"X-Frame-Options": "DENY",
	"Cache-Control": "no-store",
};

const HTML_CSP =
	"default-src 'none'; style-src 'unsafe-inline'; script-src 'none'; img-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

function jsonResponse(
	body: unknown,
	status = 200,
	extraHeaders: Record<string, string> = {},
): Response {
	return new Response(JSON.stringify(body), {
		status,
		headers: {
			...COMMON_SECURITY_HEADERS,
			"Content-Type": "application/json; charset=utf-8",
			...extraHeaders,
		},
	});
}

function htmlResponse(
	html: string,
	status = 200,
	extraHeaders: Record<string, string> = {},
): Response {
	return new Response(html, {
		status,
		headers: {
			...COMMON_SECURITY_HEADERS,
			"Content-Type": "text/html; charset=utf-8",
			"Content-Security-Policy": HTML_CSP,
			...extraHeaders,
		},
	});
}

function redirectSeeOther(location: string, extraHeaders: Record<string, string> = {}): Response {
	return new Response(null, {
		status: 303,
		headers: {
			...COMMON_SECURITY_HEADERS,
			Location: location,
			...extraHeaders,
		},
	});
}

function parsePositiveInt(raw: string | undefined, fallback: number): number {
	const n = Number.parseInt(raw ?? "", 10);
	return Number.isSafeInteger(n) && n > 0 ? n : fallback;
}

function rateLimitKey(request: Request): string {
	// Transient edge memory key only; never persisted or logged.
	return request.headers.get("CF-Connecting-IP") ?? "local";
}

async function handleDiagnosticUpload(request: Request, env: Env): Promise<Response> {
	if (request.method !== "POST") {
		return jsonResponse({ error: "method not allowed" }, 405, { Allow: "POST" });
	}

	const { success } = await env.UPLOAD_LIMITER.limit({
		key: rateLimitKey(request),
	});
	if (!success) {
		return jsonResponse({ error: "rate limit exceeded" }, 429, { "Retry-After": "60" });
	}

	const rawBody = await readBoundedJsonBody(request);
	const validated = validateDiagnosticPayload(rawBody);

	const retentionDays = Math.min(parsePositiveInt(env.RETENTION_DAYS, 30), 365);
	const dailyLimit = parsePositiveInt(env.DAILY_REPORT_LIMIT, 500);

	const inserted = await insertDiagnosticReport(env.DB, validated, {
		retentionDays,
		dailyLimit,
	});

	if (!inserted.ok) {
		return jsonResponse({ error: "daily diagnostic quota reached" }, 429, {
			"Retry-After": String(secondsUntilNextUtcMidnight()),
		});
	}

	return jsonResponse(
		{
			code: inserted.code,
			expiresAt: inserted.expiresAt,
			retentionDays,
			...(inserted.parentCode !== undefined ? { parentCode: inserted.parentCode } : {}),
		},
		201,
	);
}

async function handleAdminRoutes(request: Request, url: URL, env: Env): Promise<Response> {
	const path = url.pathname;
	const isApiRoute = path.startsWith("/admin/api/");

	if (!isAdminConfigured(env.ADMIN_TOKEN)) {
		return isApiRoute
			? jsonResponse({ error: "admin access is not configured" }, 503)
			: htmlResponse(
					renderLoginPage("服务端尚未配置足够强度的 ADMIN_TOKEN（需不少于 24 位字符）。"),
					503,
				);
	}

	if (path === "/admin/login" && request.method === "GET") {
		return redirectSeeOther("/admin");
	}

	if (path === "/admin/login" && request.method === "POST") {
		if (!verifySameOriginMutation(request)) {
			return htmlResponse(renderLoginPage("跨站登录请求已被拒绝。"), 403);
		}
		const { success } = await env.ADMIN_LIMITER.limit({
			key: rateLimitKey(request),
		});
		if (!success) {
			return htmlResponse(renderLoginPage("尝试次数过多，请一分钟后再试。"), 429, {
				"Retry-After": "60",
			});
		}
		const formData = await request.formData();
		const tokenEntry = formData.get("token");
		const submitted = typeof tokenEntry === "string" ? tokenEntry : "";
		const valid = await verifyAdminToken(submitted, env.ADMIN_TOKEN);
		if (!valid) {
			return htmlResponse(renderLoginPage("ADMIN_TOKEN 不正确。"), 401);
		}
		const sessionToken = await issueSessionToken(env.ADMIN_TOKEN);
		return redirectSeeOther("/admin", {
			"Set-Cookie": buildSessionCookie(url, sessionToken),
		});
	}

	if (path === "/admin/logout" && request.method === "POST") {
		if (!verifySameOriginMutation(request)) {
			return jsonResponse({ error: "forbidden cross-origin request" }, 403);
		}
		return redirectSeeOther("/admin", {
			"Set-Cookie": buildLogoutCookie(url),
		});
	}

	const authorized = await isAuthorizedAdminRequest(request, env.ADMIN_TOKEN);
	if (!authorized) {
		return isApiRoute
			? jsonResponse({ error: "unauthorized" }, 401)
			: htmlResponse(renderLoginPage(), 401);
	}

	// JSON Admin API
	if (path === "/admin/api/reports" && request.method === "GET") {
		const query = url.searchParams.get("q") ?? undefined;
		const onlyFeedback = url.searchParams.get("feedback") === "1";
		const onlyFollowUp = url.searchParams.get("followup") === "1";
		const limit = parsePositiveInt(url.searchParams.get("limit") ?? undefined, 50);
		const reports = await listRecentReports(env.DB, {
			query,
			onlyFeedback,
			onlyFollowUp,
			limit,
		});
		return jsonResponse({ reports });
	}

	const apiReportMatch = /^\/admin\/api\/reports\/([^/]+)$/.exec(path);
	if (apiReportMatch) {
		const rawCode = decodeURIComponent(apiReportMatch[1] ?? "");
		if (request.method === "GET") {
			const row = await getReportByCode(env.DB, rawCode);
			if (!row) return jsonResponse({ error: "report not found" }, 404);
			const related = await getRelatedReports(env.DB, row);
			const { payload_json, ...meta } = row;
			let parentSummary = null;
			if (related.parent) {
				const { payload_json: _ignoredParentJson, ...pMeta } = related.parent;
				parentSummary = pMeta;
			}
			return jsonResponse({
				...meta,
				payload: JSON.parse(payload_json) as DiagnosticReportPayload,
				parentReport: parentSummary,
				followUpReports: related.children,
			});
		}
		if (request.method === "DELETE") {
			if (!verifySameOriginMutation(request)) {
				return jsonResponse({ error: "forbidden cross-origin request" }, 403);
			}
			const deleted = await deleteReportByCode(env.DB, rawCode);
			return deleted
				? jsonResponse({ deleted: true })
				: jsonResponse({ error: "report not found" }, 404);
		}
		return jsonResponse({ error: "method not allowed" }, 405, { Allow: "GET, DELETE" });
	}

	// HTML Admin Dashboard
	if ((path === "/admin" || path === "/admin/") && request.method === "GET") {
		const query = url.searchParams.get("q") ?? "";
		const onlyFeedback = url.searchParams.get("feedback") === "1";
		const onlyFollowUp = url.searchParams.get("followup") === "1";
		const rows = await listRecentReports(env.DB, {
			query,
			onlyFeedback,
			onlyFollowUp,
			limit: 50,
		});
		return htmlResponse(renderDashboardPage(rows, query, onlyFeedback, onlyFollowUp));
	}

	const rawJsonMatch = /^\/admin\/reports\/([^/]+)\/raw\.json$/.exec(path);
	if (rawJsonMatch && request.method === "GET") {
		const rawCode = decodeURIComponent(rawJsonMatch[1] ?? "");
		const row = await getReportByCode(env.DB, rawCode);
		if (!row) return jsonResponse({ error: "report not found" }, 404);
		const pretty = JSON.stringify(JSON.parse(row.payload_json), null, 2);
		return new Response(pretty, {
			status: 200,
			headers: {
				...COMMON_SECURITY_HEADERS,
				"Content-Type": "application/json; charset=utf-8",
				"Content-Disposition": `attachment; filename="MijiaLAN-${row.code}.json"`,
			},
		});
	}

	const deleteFormMatch = /^\/admin\/reports\/([^/]+)\/delete$/.exec(path);
	if (deleteFormMatch && request.method === "POST") {
		if (!verifySameOriginMutation(request)) {
			return jsonResponse({ error: "forbidden cross-origin request" }, 403);
		}
		const rawCode = decodeURIComponent(deleteFormMatch[1] ?? "");
		await deleteReportByCode(env.DB, rawCode);
		return redirectSeeOther("/admin");
	}

	const detailMatch = /^\/admin\/reports\/([^/]+)$/.exec(path);
	if (detailMatch && request.method === "GET") {
		const rawCode = decodeURIComponent(detailMatch[1] ?? "");
		const row = await getReportByCode(env.DB, rawCode);
		if (!row) {
			return htmlResponse(renderDashboardPage([], rawCode), 404);
		}
		const related = await getRelatedReports(env.DB, row);
		const payload = JSON.parse(row.payload_json) as DiagnosticReportPayload;
		return htmlResponse(renderReportDetailPage(row, payload, related));
	}

	return jsonResponse({ error: "not found" }, 404);
}

export default {
	async fetch(request, env): Promise<Response> {
		const url = new URL(request.url);
		try {
			if (url.pathname === "/healthz" && request.method === "GET") {
				return jsonResponse({ ok: true });
			}
			if (url.pathname === "/api/v1/diagnostics") {
				return await handleDiagnosticUpload(request, env);
			}
			if (url.pathname === "/admin" || url.pathname.startsWith("/admin/")) {
				return await handleAdminRoutes(request, url, env);
			}
			return jsonResponse({ error: "not found" }, 404);
		} catch (err) {
			if (err instanceof HttpError) {
				return jsonResponse({ error: err.message }, err.status);
			}
			return jsonResponse({ error: "internal server error" }, 500);
		}
	},

	async scheduled(_controller, env, _ctx): Promise<void> {
		await purgeExpiredReports(env.DB);
	},
} satisfies ExportedHandler<Env>;
