import type { ValidatedDiagnosticReport } from "./validation.ts";

const CODE_ALPHABET = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

export interface DiagnosticReportSummaryRow {
	code: string;
	day: string;
	created_at: string;
	expires_at: string;
	app_version: string;
	build: string;
	macos: string;
	language: string;
	bridge_status: string;
	paired: number;
	accessories: number;
	device_count: number;
	offline_count: number;
	missing_spec_count: number;
	failure_count: number;
	models_summary: string;
	feedback_category: string;
	feedback_message: string;
}

export interface DiagnosticReportDetailRow extends DiagnosticReportSummaryRow {
	payload_json: string;
}

export function generateReportCode(): string {
	const random = new Uint8Array(8);
	crypto.getRandomValues(random);
	let chars = "";
	for (const byte of random) {
		chars += CODE_ALPHABET[byte & 31];
	}
	return `MJ-${chars.slice(0, 4)}-${chars.slice(4, 8)}`;
}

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

export function utcDayString(date: Date): string {
	return date.toISOString().slice(0, 10);
}

export function coarseUtcTimestamp(date: Date): string {
	return `${utcDayString(date)}T00:00:00Z`;
}

export function secondsUntilNextUtcMidnight(now: Date = new Date()): number {
	const nextMidnight = Date.UTC(
		now.getUTCFullYear(),
		now.getUTCMonth(),
		now.getUTCDate() + 1,
		0,
		0,
		0,
	);
	return Math.max(1, Math.ceil((nextMidnight - now.getTime()) / 1000));
}

export type InsertReportResult =
	| { ok: true; code: string; createdAt: string; expiresAt: string }
	| { ok: false; reason: "daily_limit" };

export async function insertDiagnosticReport(
	db: D1Database,
	report: ValidatedDiagnosticReport,
	options: {
		retentionDays: number;
		dailyLimit: number;
		now?: Date;
	},
): Promise<InsertReportResult> {
	const now = options.now ?? new Date();
	const day = utcDayString(now);
	// Coarsen stored timestamps to UTC day precision to prevent timing correlation.
	const createdAt = coarseUtcTimestamp(now);
	const expiresAt = coarseUtcTimestamp(
		new Date(now.getTime() + options.retentionDays * 24 * 60 * 60 * 1000),
	);

	for (let attempt = 0; attempt < 4; attempt++) {
		const code = generateReportCode();
		const result = await db
			.prepare(
				`INSERT OR IGNORE INTO diagnostic_reports (
					code, day, created_at, expires_at,
					app_version, build, macos, language,
					bridge_status, paired, accessories,
					device_count, offline_count, missing_spec_count, failure_count,
					models_summary, feedback_category, feedback_message, payload_json
				)
				SELECT
					?1, ?2, ?3, ?4,
					?5, ?6, ?7, ?8,
					?9, ?10, ?11,
					?12, ?13, ?14, ?15,
					?16, ?17, ?18, ?19
				WHERE (SELECT COUNT(*) FROM diagnostic_reports WHERE day = ?2) < ?20`,
			)
			.bind(
				code,
				day,
				createdAt,
				expiresAt,
				report.appVersion,
				report.build,
				report.macOS,
				report.language,
				report.bridgeStatus,
				report.paired ? 1 : 0,
				report.accessories,
				report.deviceCount,
				report.offlineCount,
				report.missingSpecCount,
				report.failureCount,
				report.modelsSummary,
				report.feedbackCategory,
				report.feedbackMessage,
				report.canonicalJson,
				options.dailyLimit,
			)
			.run();

		if ((result.meta?.changes ?? 0) === 1) {
			return { ok: true, code, createdAt, expiresAt };
		}

		const countRow = await db
			.prepare("SELECT COUNT(*) AS total FROM diagnostic_reports WHERE day = ?1")
			.bind(day)
			.first<{ total: number }>();

		if ((countRow?.total ?? 0) >= options.dailyLimit) {
			return { ok: false, reason: "daily_limit" };
		}
	}

	throw new Error("failed to allocate unique report code");
}

function escapeLikePattern(term: string): string {
	return term.replace(/[\\%_]/g, (ch) => `\\${ch}`);
}

const SUMMARY_COLUMNS = `
	code, day, created_at, expires_at,
	app_version, build, macos, language,
	bridge_status, paired, accessories,
	device_count, offline_count, missing_spec_count, failure_count,
	models_summary, feedback_category, feedback_message
`;

export async function listRecentReports(
	db: D1Database,
	options: {
		query?: string;
		onlyFeedback?: boolean;
		limit?: number;
		nowIso?: string;
	} = {},
): Promise<DiagnosticReportSummaryRow[]> {
	const limit = Math.min(Math.max(options.limit ?? 50, 1), 200);
	const nowIso = options.nowIso ?? new Date().toISOString();
	const rawQuery = options.query?.trim() ?? "";
	const feedbackClause = options.onlyFeedback
		? " AND (feedback_category != '' OR feedback_message != '')"
		: "";

	if (!rawQuery) {
		const { results } = await db
			.prepare(
				`SELECT ${SUMMARY_COLUMNS}
				FROM diagnostic_reports
				WHERE expires_at > ?1${feedbackClause}
				ORDER BY created_at DESC, (feedback_category != '' OR feedback_message != '') DESC, code ASC
				LIMIT ?2`,
			)
			.bind(nowIso, limit)
			.all<DiagnosticReportSummaryRow>();
		return results;
	}

	const normalizedCode = normalizeReportCode(rawQuery);
	if (normalizedCode) {
		const row = await db
			.prepare(
				`SELECT ${SUMMARY_COLUMNS}
				FROM diagnostic_reports
				WHERE code = ?1 AND expires_at > ?2${feedbackClause}`,
			)
			.bind(normalizedCode, nowIso)
			.first<DiagnosticReportSummaryRow>();
		return row ? [row] : [];
	}

	const pattern = `%${escapeLikePattern(rawQuery)}%`;
	const { results } = await db
		.prepare(
			`SELECT ${SUMMARY_COLUMNS}
			FROM diagnostic_reports
			WHERE expires_at > ?1${feedbackClause}
			  AND (
				code LIKE ?2 ESCAPE '\\'
				OR models_summary LIKE ?2 ESCAPE '\\'
				OR app_version LIKE ?2 ESCAPE '\\'
				OR bridge_status LIKE ?2 ESCAPE '\\'
				OR macos LIKE ?2 ESCAPE '\\'
				OR feedback_category LIKE ?2 ESCAPE '\\'
				OR feedback_message LIKE ?2 ESCAPE '\\'
			  )
			ORDER BY created_at DESC, (feedback_category != '' OR feedback_message != '') DESC, code ASC
			LIMIT ?3`,
		)
		.bind(nowIso, pattern, limit)
		.all<DiagnosticReportSummaryRow>();
	return results;
}

export async function getReportByCode(
	db: D1Database,
	rawCode: string,
	nowIso: string = new Date().toISOString(),
): Promise<DiagnosticReportDetailRow | null> {
	const code = normalizeReportCode(rawCode);
	if (!code) return null;
	return db
		.prepare(
			`SELECT ${SUMMARY_COLUMNS}, payload_json
			FROM diagnostic_reports
			WHERE code = ?1 AND expires_at > ?2`,
		)
		.bind(code, nowIso)
		.first<DiagnosticReportDetailRow>();
}

export async function deleteReportByCode(db: D1Database, rawCode: string): Promise<boolean> {
	const code = normalizeReportCode(rawCode);
	if (!code) return false;
	const res = await db.prepare("DELETE FROM diagnostic_reports WHERE code = ?1").bind(code).run();
	return (res.meta?.changes ?? 0) > 0;
}

export async function purgeExpiredReports(
	db: D1Database,
	nowIso: string = new Date().toISOString(),
): Promise<number> {
	const res = await db
		.prepare("DELETE FROM diagnostic_reports WHERE expires_at <= ?1")
		.bind(nowIso)
		.run();
	return res.meta?.changes ?? 0;
}
