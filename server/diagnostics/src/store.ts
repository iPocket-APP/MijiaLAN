import {
	CODE_ALPHABET,
	type FollowUpOutcome,
	normalizeReportCode,
	type ValidatedDiagnosticReport,
} from "./validation.ts";

export { normalizeReportCode };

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
	parent_code: string;
	follow_up_outcome: FollowUpOutcome | "";
}

export interface DiagnosticReportDetailRow extends DiagnosticReportSummaryRow {
	payload_json: string;
}

export interface RelatedDiagnosticReports {
	parent: DiagnosticReportDetailRow | null;
	children: DiagnosticReportSummaryRow[];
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
	| {
			ok: true;
			code: string;
			createdAt: string;
			expiresAt: string;
			parentCode?: string;
	  }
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

	const parentCode = report.followUp?.parentCode ?? "";
	const followUpOutcome: FollowUpOutcome | "" = report.followUp?.outcome ?? "";

	for (let attempt = 0; attempt < 4; attempt++) {
		const code = generateReportCode();
		const result = await db
			.prepare(
				`INSERT OR IGNORE INTO diagnostic_reports (
					code, day, created_at, expires_at,
					app_version, build, macos, language,
					bridge_status, paired, accessories,
					device_count, offline_count, missing_spec_count, failure_count,
					models_summary, feedback_category, feedback_message,
					parent_code, follow_up_outcome,
					payload_json
				)
				SELECT
					?1, ?2, ?3, ?4,
					?5, ?6, ?7, ?8,
					?9, ?10, ?11,
					?12, ?13, ?14, ?15,
					?16, ?17, ?18,
					?19, ?20,
					?21
				WHERE (SELECT COUNT(*) FROM diagnostic_reports WHERE day = ?2) < ?22`,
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
				parentCode,
				followUpOutcome,
				report.canonicalJson,
				options.dailyLimit,
			)
			.run();

		if ((result.meta?.changes ?? 0) === 1) {
			return {
				ok: true,
				code,
				createdAt,
				expiresAt,
				...(parentCode ? { parentCode } : {}),
			};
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
	models_summary, feedback_category, feedback_message,
	parent_code, follow_up_outcome
`;

export async function listRecentReports(
	db: D1Database,
	options: {
		query?: string;
		onlyFeedback?: boolean;
		onlyFollowUp?: boolean;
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
	const followUpClause = options.onlyFollowUp ? " AND parent_code != ''" : "";
	const filterClause = `${feedbackClause}${followUpClause}`;

	if (!rawQuery) {
		const { results } = await db
			.prepare(
				`SELECT ${SUMMARY_COLUMNS}
				FROM diagnostic_reports
				WHERE expires_at > ?1${filterClause}
				ORDER BY created_at DESC, (parent_code != '') DESC, (feedback_category != '' OR feedback_message != '') DESC, code ASC
				LIMIT ?2`,
			)
			.bind(nowIso, limit)
			.all<DiagnosticReportSummaryRow>();
		return results;
	}

	const normalizedCode = normalizeReportCode(rawQuery);
	if (normalizedCode) {
		const { results } = await db
			.prepare(
				`SELECT ${SUMMARY_COLUMNS}
				FROM diagnostic_reports
				WHERE (code = ?1 OR parent_code = ?1) AND expires_at > ?2${filterClause}
				ORDER BY (code = ?1) DESC, created_at ASC, code ASC
				LIMIT ?3`,
			)
			.bind(normalizedCode, nowIso, limit)
			.all<DiagnosticReportSummaryRow>();
		return results;
	}

	const pattern = `%${escapeLikePattern(rawQuery)}%`;
	const { results } = await db
		.prepare(
			`SELECT ${SUMMARY_COLUMNS}
			FROM diagnostic_reports
			WHERE expires_at > ?1${filterClause}
			  AND (
				code LIKE ?2 ESCAPE '\\'
				OR parent_code LIKE ?2 ESCAPE '\\'
				OR models_summary LIKE ?2 ESCAPE '\\'
				OR app_version LIKE ?2 ESCAPE '\\'
				OR bridge_status LIKE ?2 ESCAPE '\\'
				OR macos LIKE ?2 ESCAPE '\\'
				OR feedback_category LIKE ?2 ESCAPE '\\'
				OR feedback_message LIKE ?2 ESCAPE '\\'
			  )
			ORDER BY created_at DESC, (parent_code != '') DESC, (feedback_category != '' OR feedback_message != '') DESC, code ASC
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

export async function getRelatedReports(
	db: D1Database,
	row: DiagnosticReportSummaryRow,
	nowIso: string = new Date().toISOString(),
): Promise<RelatedDiagnosticReports> {
	const parentPromise = row.parent_code ? getReportByCode(db, row.parent_code, nowIso) : null;
	const childrenPromise = db
		.prepare(
			`SELECT ${SUMMARY_COLUMNS}
			FROM diagnostic_reports
			WHERE parent_code = ?1 AND expires_at > ?2
			ORDER BY created_at ASC, code ASC
			LIMIT 50`,
		)
		.bind(row.code, nowIso)
		.all<DiagnosticReportSummaryRow>();

	const [parent, childrenResult] = await Promise.all([parentPromise, childrenPromise]);
	return {
		parent,
		children: childrenResult.results,
	};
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
