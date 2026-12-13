import AppKit
import MijiaCore
import MijiaLAN
import SwiftUI

/// In-panel issue reporting view opened from the top-bar `?` button.
/// Sends the user's selected category and problem description together with the zero-privacy diagnostic snapshot.
struct ControlCenterFeedback: View {
    @ObservedObject var model: AppModel
    @ObservedObject var draft: PanelFeedbackDraft
    @Environment(\.colorScheme) private var scheme
    @Environment(\.panelPresented) private var panelPresented
    @FocusState private var editorFocused: Bool
    @State private var copiedCode: String?

    private static let topRowCategories: [DiagnosticReport.FeedbackCategory] = [.pairing, .offline, .control]
    private static let bottomRowCategories: [DiagnosticReport.FeedbackCategory] = [.status, .other]

    private var maxCharacters: Int { DiagnosticReport.Feedback.maxMessageCharacters }

    var body: some View {
        let palette = ControlCenterPalette(scheme: scheme)
        VStack(alignment: .leading, spacing: 12) {
            Text(L10n.tr(
                "选择问题类型或简要描述现象，点击发送后会将匿名设备诊断一并传回诊断台。",
                "Pick an issue type or describe what happened. Sending attaches an anonymous technical snapshot."
            ))
            .font(.system(size: 12))
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)

            VStack(alignment: .leading, spacing: 7) {
                Text(L10n.tr("问题类型", "Issue Type"))
                    .font(.system(size: 12, weight: .semibold))
                    .padding(.leading, 2)

                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        ForEach(Self.topRowCategories, id: \.self) { category in
                            FeedbackCategoryChip(
                                category: category,
                                isSelected: draft.category == category,
                                palette: palette
                            ) {
                                toggleCategory(category)
                            }
                        }
                    }
                    HStack(spacing: 6) {
                        ForEach(Self.bottomRowCategories, id: \.self) { category in
                            FeedbackCategoryChip(
                                category: category,
                                isSelected: draft.category == category,
                                palette: palette
                            ) {
                                toggleCategory(category)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                }
            }

            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text(L10n.tr("问题描述", "Description"))
                        .font(.system(size: 12, weight: .semibold))
                        .padding(.leading, 2)
                    Spacer()
                    Text("\(draft.message.count)/\(maxCharacters)")
                        .font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(draft.message.count >= maxCharacters - 30 ? .orange : .secondary)
                }

                ZStack(alignment: .topLeading) {
                    TextEditor(text: $draft.message)
                        .font(.system(size: 12.5))
                        .focused($editorFocused)
                        .hideTextEditorBackground()
                        .padding(.horizontal, 6)
                        .padding(.vertical, 6)
                        .frame(height: 104)
                        .accessibilityLabel(L10n.tr("问题描述", "Problem Description"))

                    if draft.message.isEmpty {
                        Text(L10n.tr(
                            "例如：哪台设备在「家庭」里显示感叹号，或扫码配对时提示什么。\n请勿填写密码、手机号等个人信息。",
                            "e.g. Which accessory shows an alert in Home, or what message appeared during pairing.\nPlease do not include passwords, phone numbers, or personal info."
                        ))
                        .font(.system(size: 12))
                        .foregroundStyle(.tertiary)
                        .padding(.horizontal, 11)
                        .padding(.vertical, 7)
                        .allowsHitTesting(false)
                    }
                }
                .background(palette.subtle, in: .rect(cornerRadius: 10))
                .overlay {
                    RoundedRectangle(cornerRadius: 10)
                        .strokeBorder(
                            editorFocused ? Color.accentColor.opacity(0.65) : Color.primary.opacity(0.09),
                            lineWidth: editorFocused ? 1.2 : 0.6
                        )
                }
            }

            statusView(palette: palette)

            if model.diagnosticsUploadCooldownUntil != nil {
                TimelineView(PanelTimelineSchedule(interval: 1, isActive: panelPresented)) { context in
                    submitButton(cooldownRemaining: model.remainingDiagnosticsCooldownSeconds(at: context.date))
                }
            } else {
                submitButton(cooldownRemaining: 0)
            }

            HStack(alignment: .top, spacing: 6) {
                Image(systemName: "lock.shield")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .padding(.top, 1)
                    .accessibilityHidden(true)
                Text(L10n.tr(
                    "零隐私保护：仅附带公开设备型号与错误状态，不含自定义名称、实时读数、IP、token 或个人信息。",
                    "Zero-privacy report: includes only public device models and error codes—no custom names, live readings, IPs, tokens, or personal info."
                ))
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 16)
        .onValueChange(of: model.feedbackUpload) { state in
            if case .sent = state {
                editorFocused = false
                draft.clear()
            }
        }
        .onValueChange(of: draft.message) { newValue in
            if !newValue.isEmpty {
                model.clearFeedbackUploadReceipt()
            }
        }
    }

    private func toggleCategory(_ category: DiagnosticReport.FeedbackCategory) {
        model.clearFeedbackUploadReceipt()
        if draft.category == category {
            draft.category = nil
        } else {
            draft.category = category
        }
    }

    @ViewBuilder
    private func submitButton(cooldownRemaining: Int) -> some View {
        let onCooldown = cooldownRemaining > 0
        let canSend = draft.hasContent && !model.isBusyWithDiagnostics && !onCooldown

        Button {
            copiedCode = nil
            editorFocused = false
            model.sendIssueFeedback(draft.buildFeedback())
        } label: {
            Group {
                if model.feedbackUpload == .sending {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text(L10n.tr("正在读取诊断并发送…", "Reading diagnostics & sending…"))
                    }
                } else if onCooldown {
                    Text(L10n.tr("请等待 \(cooldownRemaining) 秒后再发送", "Wait \(cooldownRemaining)s to Send Again"))
                        .monospacedDigit()
                } else {
                    Label(L10n.tr("发送反馈与诊断", "Send Feedback & Diagnostics"), systemImage: "paperplane.fill")
                }
            }
            .font(.system(size: 13, weight: .medium))
            .frame(maxWidth: .infinity)
            .padding(.vertical, 3)
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.regular)
        .disabled(!canSend)
    }

    @ViewBuilder
    private func statusView(palette: ControlCenterPalette) -> some View {
        switch model.feedbackUpload {
        case .idle, .sending:
            EmptyView()
        case .sent(let receipt):
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                        .font(.system(size: 14))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L10n.tr("已发送至诊断后台", "Sent to Diagnostics"))
                            .font(.system(size: 12, weight: .semibold))
                        HStack(spacing: 4) {
                            Text(L10n.tr("诊断码", "Code"))
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                            Text(receipt.code)
                                .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                                .textSelection(.enabled)
                        }
                    }
                    Spacer(minLength: 4)
                    Button(copiedCode == receipt.code ? L10n.tr("已复制", "Copied") : L10n.tr("复制诊断码", "Copy Code")) {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(receipt.code, forType: .string)
                        copiedCode = receipt.code
                    }
                    .controlSize(.small)
                }
                Text(L10n.tr(
                    "如需开发者跟进回复，可在 GitHub Issue 或邮件中附上该诊断码。",
                    "If you need a follow-up reply, include this code in a GitHub Issue or email."
                ))
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
            .padding(10)
            .background(palette.subtle, in: .rect(cornerRadius: 10))
            .overlay {
                RoundedRectangle(cornerRadius: 10)
                    .strokeBorder(Color.green.opacity(0.35), lineWidth: 0.8)
            }
        case .failed(let message):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "exclamationmark.circle.fill")
                    .foregroundStyle(.orange)
                    .font(.system(size: 12))
                Text(L10n.tr("发送失败：\(message)", "Could not send: \(message)"))
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

private struct FeedbackCategoryChip: View {
    let category: DiagnosticReport.FeedbackCategory
    let isSelected: Bool
    let palette: ControlCenterPalette
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        Button(action: action) {
            Text(category.title)
                .font(.system(size: 12, weight: isSelected ? .semibold : .regular))
                .foregroundStyle(isSelected ? Color.accentColor : .primary)
                .lineLimit(1)
                .padding(.horizontal, 11)
                .padding(.vertical, 5)
                .background(
                    isSelected
                        ? Color.accentColor.opacity(palette.scheme == .dark ? 0.22 : 0.13)
                        : (hovered ? Color.primary.opacity(palette.scheme == .dark ? 0.13 : 0.09) : palette.tile),
                    in: Capsule()
                )
                .overlay {
                    Capsule()
                        .strokeBorder(
                            isSelected ? Color.accentColor.opacity(0.65) : Color.primary.opacity(0.07),
                            lineWidth: isSelected ? 1 : 0.5
                        )
                }
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

private extension View {
    @ViewBuilder
    func hideTextEditorBackground() -> some View {
        if #available(macOS 13.0, *) {
            scrollContentBackground(.hidden)
        } else {
            self
        }
    }
}
