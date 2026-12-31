//! Layout of Bolt's side panel: introduction, conversation, tasks, and the chat bar.

use std::rc::Rc;

use accesskit::Role;

use super::chats::{ChatList, can_list_chats};
use super::{
    AiCheckRow, AiChip, AiQuoteView, BODY_TEXT, CAPTION_TEXT, ConnectView, DockedTab, LABEL,
    MESSAGE_TEXT, PANEL_HEADING, PANEL_TITLE, PROMPT_TEXT, READING_LINE, READING_TEXT, ROW_HEIGHT,
    Region, Scene, Target, ai_chips,
};
use crate::agent::{Task, TaskStatus};
use crate::geometry::Rect;
use crate::model::{NEW_TAB_URL, UiModel, host, site_icon, tab_title};
use crate::rich::Rich;
use crate::state::{AiNotice, AiStatus, UiState};
use crate::text::{TextEngine, TextStyle, Wrapped};
use crate::theme;
use crate::voice::VoicePhase;

const HEADER_HEIGHT: f32 = 60.0;
const PADDING: f32 = 20.0;
const HEADING_LINE: f32 = 28.0;
/// Widest line in a message bubble.
const BUBBLE_TEXT_WIDTH: f32 = 256.0;

const AGENT_ROW: f32 = 28.0;
const STEP_ROW: f32 = 28.0;
const STEPS_TOP: f32 = 44.0;
const FILE_CARD: f32 = 56.0;

/// Visual size of the round buttons in the chat bar; their targets are 44 px.
pub(crate) const COMPOSER_BUTTON: f32 = 36.0;
const CHIP_ROW: f32 = 36.0;
const CHIP_LABEL_WIDTH: f32 = 150.0;
/// Rows of attachments shown before they scroll.
const CHIP_ROWS_SHOWN: usize = 2;

/// Height and width of the butterfly above the heading.
const INTRO_BUTTERFLY: f32 = 80.0;
/// Height and width of the one that works beside the chat bar.
const PERCHED_BUTTERFLY: f32 = 52.0;

/// Space around the text of the approval card: above it, and below it with the buttons.
const CARD_TOP: f32 = 14.0;
const CARD_BOTTOM: f32 = 6.0 + 44.0 + 8.0;
const CARD_PADDING: f32 = 16.0;
/// Space between the title of the card and its details.
const TITLE_GAP: f32 = 3.0;
/// Longer details scroll.
const MAX_DETAIL: f32 = 11.5 * READING_LINE;
/// The least of the details that shows below the title before that starts to scroll too.
const MIN_DETAIL: f32 = 2.5 * READING_LINE;
pub(crate) const MORE_BELOW: &str = "More below";

/// Width of the text on the approval card.
pub(crate) fn approval_text_width(window: f32) -> f32 {
    theme::AI_PANEL_WIDTH.min(window) - 2.0 * PADDING - 2.0 * CARD_PADDING
}

/// Height of the part of `content` that fits in `room`. If there is more, half a line shows at the
/// end, so that nobody takes it for all.
fn cut_height(content: f32, room: f32) -> f32 {
    if content <= room {
        return content;
    }
    let lines = (room / READING_LINE - 0.5).floor().max(1.0);
    (lines + 0.5) * READING_LINE
}

/// Wrapped text at a fixed position.
#[derive(Debug, Clone, Default)]
pub struct TextBlock {
    pub x: f32,
    pub top: f32,
    pub text: Rc<Wrapped>,
}

impl TextBlock {
    /// Number of lines.
    pub(super) fn rows(&self) -> usize {
        self.text.ranges.len()
    }
}

/// Something Bolt wrote, at a fixed position.
#[derive(Debug, Clone, Default)]
pub struct RichBlock {
    pub x: f32,
    pub top: f32,
    pub text: Rc<Rich>,
}

/// A text button in the panel header.
#[derive(Debug, Clone)]
pub struct HeaderButton {
    pub target: Target,
    pub rect: Rect,
    pub label: &'static str,
}

/// Where the butterfly sits, and its height, which is also its width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ButterflyView {
    pub cx: f32,
    pub top: f32,
    pub size: f32,
    /// It is part of the conversation, so it is cut off where that ends.
    pub in_conversation: bool,
}

/// Everything one message shows in the conversation.
#[derive(Debug, Clone, Default)]
pub struct AiMessageLayout {
    /// From where to where it reaches.
    pub top: f32,
    pub bottom: f32,
    /// The person wrote it, so it is in a bubble at the right.
    pub from_user: bool,
    /// What the person wrote, as they wrote it.
    pub text: TextBlock,
    /// What Bolt wrote.
    pub answer: RichBlock,
    /// Names of files sent with it.
    pub files: Option<String>,
    pub quote: Option<AiQuoteView>,
    pub follow_up: Option<TextBlock>,
    /// A reminder that the answer may be wrong, above the buttons.
    pub reminder: Option<(&'static str, f32)>,
    pub copy_rect: Option<Rect>,
    pub retry_rect: Option<Rect>,
}

/// A rendered AI notice card.
#[derive(Debug, Clone)]
pub struct AiNoticeView {
    pub rect: Rect,
    pub title: String,
    pub body: TextBlock,
    pub actions: Vec<(Rect, &'static str)>,
}

/// Positions of one task in the conversation. Texts come from the task itself.
#[derive(Debug, Clone, Default)]
pub struct TaskView {
    pub agents: Vec<Rect>,
    pub card: Rect,
    pub steps: Vec<Rect>,
    pub files: Vec<Rect>,
    pub result: Option<RichBlock>,
}

/// The question that waits for a click, pinned above the chat bar.
#[derive(Debug, Clone)]
pub struct ApprovalView {
    pub id: u64,
    pub rect: Rect,
    pub title: TextBlock,
    pub detail: TextBlock,
    /// The part of the text that scrolls. The buttons are always below it.
    pub text: Rect,
    /// The title scrolls along with the details, as there is no room to keep it in place.
    pub title_scrolls: bool,
    pub scroll: f32,
    pub max_scroll: f32,
    pub confirm: String,
    pub submit: Rect,
    pub decline: Rect,
    /// Where it says that the text goes on below, while it does.
    pub more_below: Option<Rect>,
}

/// A file waiting to go with the next message.
#[derive(Debug, Clone)]
pub struct AttachmentChip {
    /// Empty while scrolled out of view.
    pub rect: Rect,
    pub remove: Rect,
    pub row: usize,
    pub label: String,
}

/// AI panel positions.
#[derive(Debug, Clone, Default)]
pub struct AiPanel {
    pub rect: Rect,
    pub overlay: bool,
    pub header: Rect,
    pub header_buttons: Vec<HeaderButton>,
    pub close: Rect,
    /// Bolt's name, when it opens the model menu.
    pub menu: Option<Rect>,
    /// Name of the chat being shown, under Bolt's.
    pub chat_title: Option<String>,
    /// The saved chats, shown in place of the conversation.
    pub chats: Option<ChatList>,
    /// The connect form, shown in place of the chat.
    pub connect: Option<ConnectView>,
    pub connected: bool,
    pub butterfly: Option<ButterflyView>,
    pub heading: Option<TextBlock>,
    pub intro: Option<TextBlock>,
    pub question_top: Option<f32>,
    pub check_rows: Vec<AiCheckRow>,
    pub hint_rect: Option<Rect>,
    /// What sharing a tab means, under the list.
    pub hint: Option<TextBlock>,
    pub chips: Vec<AiChip>,
    pub conversation: Rect,
    /// How far the conversation is scrolled from its top, and how far it can be.
    pub scroll: f32,
    pub max_scroll: f32,
    pub message_layouts: Vec<AiMessageLayout>,
    pub tasks: Vec<TaskView>,
    pub notice_views: Vec<AiNoticeView>,
    pub status_y: Option<f32>,
    pub approval: Option<ApprovalView>,
    /// One-off message above the chat bar.
    pub note: Option<TextBlock>,
    pub docked_strip: Rect,
    pub docked_tabs: Vec<DockedTab>,
    pub add_tab: Option<Rect>,
    pub composer: Rect,
    pub attachments: Vec<AttachmentChip>,
    pub attachment_rows: usize,
    pub attach: Rect,
    pub placeholder: &'static str,
    pub prompt: Rect,
    pub mic: Rect,
    /// The voice pill once fully stretched.
    pub voice_pill: Rect,
    pub voice_cancel: Rect,
    pub send: Rect,
    pub send_ready: bool,
    pub status: AiStatus,
}

/// Room for the question above the tab checklist.
const QUESTION_HEIGHT: f32 = 26.0;

/// Wrap `content` to `width`.
pub(super) fn block(
    text: &mut TextEngine,
    content: &str,
    style: TextStyle,
    (x, top, width): (f32, f32, f32),
) -> TextBlock {
    let text = text.wrap(content, style, width);
    TextBlock { x, top, text }
}

/// What the chat bar is for right now.
fn placeholder(state: &UiState, model: &UiModel) -> &'static str {
    if state.active_task().is_some() {
        "Steer Bolt"
    } else if !model.agents_ready {
        "Ask Bolt"
    } else {
        "Give Bolt a task"
    }
}

impl AiPanel {
    fn place_header(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let rect = self.rect;
        self.header = rect.child(0.0, 0.0, rect.w, HEADER_HEIGHT);
        self.close = rect.child(rect.w - 50.0, 8.0, 44.0, 44.0);
        if state.connect.is_shown(model) {
            return;
        }
        if model.assistant.is_some() {
            let w = text.width("Bolt", PANEL_TITLE) + 48.0;
            self.menu = Some(rect.child(8.0, 8.0, w.ceil(), 44.0));
        }
        // Right to left.
        let buttons: &[(Target, &'static str)] = match state.active_task().map(Task::status) {
            Some(TaskStatus::Paused) => &[(Target::AiPause, "Resume"), (Target::AiStop, "Stop")],
            Some(_) => &[(Target::AiPause, "Pause")],
            None if state.has_conversation() => &[(Target::AiNewChat, "New chat")],
            None => &[],
        };
        let chats: &[(Target, &'static str)] = if state.shows_chats(model) {
            &[(Target::AiChats, "Back")]
        } else if can_list_chats(model) {
            &[(Target::AiChats, "Chats")]
        } else {
            &[]
        };
        let mut right = self.close.x;
        for &(target, label) in buttons.iter().chain(chats) {
            let w = (text.width(label, LABEL) + 24.0).ceil().max(44.0);
            right -= w;
            self.header_buttons.push(HeaderButton {
                target,
                rect: Rect::new(right, rect.y + 8.0, w, 44.0),
                label,
            });
        }
        self.header_buttons.reverse();
        if self.menu.is_some()
            && let Some(title) = model.chat_title()
        {
            let room = right - 8.0 - (rect.x + PADDING);
            self.chat_title = Some(text.fit(title, CAPTION_TEXT, room));
        }
    }

    /// The chat bar grows with its message (1 to 5 lines) and its attachments.
    fn place_composer(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let box_w = self.rect.w - 2.0 * PADDING;
        let prompt_w = box_w - 54.0 - 96.0;
        let lines = text.wrap(&state.prompt.display(), PROMPT_TEXT, prompt_w);
        let bar_h = lines.ranges.len().clamp(1, 5) as f32 * READING_LINE + 35.0;

        // Lay chips out in rows first, to know how many rows there are.
        let mut places = Vec::new();
        let (mut row, mut x) = (0_usize, 0.0_f32);
        for file in &state.attachments {
            let label = text.fit(&file.name, LABEL, CHIP_LABEL_WIDTH);
            let w = (text.width(&label, LABEL) + 30.0 + 32.0).ceil();
            if x > 0.0 && x + w > box_w - 20.0 {
                row += 1;
                x = 0.0;
            }
            places.push((row, x, w, label));
            x += w + 6.0;
        }
        self.attachment_rows = if places.is_empty() { 0 } else { row + 1 };
        let shown = self.attachment_rows.min(CHIP_ROWS_SHOWN);
        let chips_h = if shown == 0 {
            0.0
        } else {
            shown as f32 * CHIP_ROW + 4.0
        };

        let h = bar_h + chips_h;
        self.composer = Rect::new(
            self.rect.x + PADDING,
            self.rect.bottom() - PADDING - h,
            box_w,
            h,
        );
        let bar = self.composer.child(0.0, chips_h, box_w, bar_h);
        let first = state.attachment_row.min(self.attachment_rows - shown);
        for (row, x, w, label) in places {
            let visible = (first..first + shown).contains(&row);
            let rect = if visible {
                let top = 8.0 + (row - first) as f32 * CHIP_ROW;
                self.composer.child(10.0 + x, top, w, CHIP_ROW - 6.0)
            } else {
                Rect::default()
            };
            let remove = if visible {
                Rect::new(rect.right() - 32.0, rect.y - 3.0, 32.0, CHIP_ROW)
            } else {
                Rect::default()
            };
            self.attachments.push(AttachmentChip {
                rect,
                remove,
                row,
                label,
            });
        }

        let button = |x: f32| bar.child(x, bar_h - 50.0, 44.0, 44.0);
        self.attach = button(6.0);
        self.prompt = bar.child(54.0, 18.0, prompt_w, bar_h - 35.0);
        self.mic = button(box_w - 92.0);
        self.send = button(box_w - 50.0);
        let pill_w = box_w - 62.0;
        self.voice_pill = bar.child(10.0, bar_h - 46.0, pill_w, COMPOSER_BUTTON);
        self.voice_cancel = button(6.0);
        self.placeholder = placeholder(state, model);
        self.send_ready = model.ai_connected
            && !state.prompt.text().trim().is_empty()
            && (!model.agents_ready
                || !state.shared_tabs.is_empty()
                || state.active_task().is_some());
        self.docked_strip = Rect::new(
            self.composer.x,
            self.composer.y - ROW_HEIGHT,
            box_w,
            ROW_HEIGHT,
        );
    }

    /// The shape of the first shared tab, which is outlined together with the chat bar.
    pub(crate) fn joined_tab(&self) -> Option<Rect> {
        let first = self.docked_tabs.first()?;
        first.tab_id.map(|_| first.shape())
    }

    /// Shared tabs sitting on top of the chat bar.
    fn place_docked_tabs(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let panel = self;
        let is_reading = state.ai_status == AiStatus::Reading;
        // The perched butterfly needs the right end of the strip, so tabs shrink to icons.
        let perched = !state.tasks.is_empty();
        let shown_at_most = if perched { 4 } else { 5 };
        // The first tab's foot reaches 10 px out, to where the chat bar's round corner ends.
        let mut dx = panel.docked_strip.x + crate::theme::RADIUS_COMPOSER + 10.0;
        let dy = panel.docked_strip.y;
        let shared = &state.shared_tabs;
        match shared.len() {
            0 => {
                panel.docked_tabs.push(DockedTab {
                    rect: Rect::new(dx, dy, 150.0, 44.0),
                    tab_id: None,
                    remove: None,
                    icon: None,
                    label: "No tabs picked".to_string(),
                    full_title: "No tabs picked".to_string(),
                    icon_only: false,
                    overflow: false,
                    reading: false,
                });
            }
            1 => {
                let id = shared[0];
                if let Some(tab) = model.tab(id) {
                    let w = 196.0;
                    let title = tab_title(tab);
                    let fitted = text.fit(title, LABEL, 126.0);
                    panel.docked_tabs.push(DockedTab {
                        rect: Rect::new(dx, dy, w, 44.0),
                        tab_id: Some(id),
                        remove: Some(Rect::new(dx + w - 44.0, dy, 44.0, 44.0)),
                        icon: Some(site_icon(&tab.url)),
                        label: fitted,
                        full_title: title.to_string(),
                        icon_only: false,
                        overflow: false,
                        reading: is_reading,
                    });
                    dx += w;
                }
                panel.add_tab = Some(Rect::new(dx, dy, 44.0, 44.0));
            }
            2 if !perched => {
                let w = 134.0;
                for &id in shared {
                    if let Some(tab) = model.tab(id) {
                        let title = tab_title(tab);
                        let fitted = text.fit(title, LABEL, 70.0);
                        panel.docked_tabs.push(DockedTab {
                            rect: Rect::new(dx, dy, w, 44.0),
                            tab_id: Some(id),
                            remove: Some(Rect::new(dx + w - 44.0, dy, 44.0, 44.0)),
                            icon: Some(site_icon(&tab.url)),
                            label: fitted,
                            full_title: title.to_string(),
                            icon_only: false,
                            overflow: false,
                            reading: is_reading,
                        });
                        dx += w;
                    }
                }
                panel.add_tab = Some(Rect::new(dx, dy, 44.0, 44.0));
            }
            n => {
                let show_count = if n > shown_at_most {
                    shown_at_most - 1
                } else {
                    n
                };
                for &id in &shared[..show_count] {
                    if let Some(tab) = model.tab(id) {
                        let title = tab_title(tab);
                        panel.docked_tabs.push(DockedTab {
                            rect: Rect::new(dx, dy, 48.0, 44.0),
                            tab_id: Some(id),
                            remove: None,
                            icon: Some(site_icon(&tab.url)),
                            label: String::new(),
                            full_title: title.to_string(),
                            icon_only: true,
                            overflow: false,
                            reading: is_reading,
                        });
                        dx += 48.0;
                    }
                }
                if n > shown_at_most {
                    let extra = n - show_count;
                    panel.docked_tabs.push(DockedTab {
                        rect: Rect::new(dx, dy, 48.0, 44.0),
                        tab_id: None,
                        remove: None,
                        icon: None,
                        label: format!("+{extra}"),
                        full_title: format!("{extra} more shared tabs"),
                        icon_only: false,
                        overflow: true,
                        reading: false,
                    });
                    dx += 48.0;
                }
                panel.add_tab = Some(Rect::new(dx, dy, 44.0, 44.0));
            }
        }
    }

    /// Bolt introducing itself, from the bottom up. Parts that do not fit are left out.
    fn place_intro(
        &mut self,
        heading: &str,
        body: Option<&str>,
        bottom: f32,
        text: &mut TextEngine,
    ) {
        let (x, w) = (self.rect.x + PADDING, self.rect.w - 2.0 * PADDING);
        let limit = self.header.bottom();
        let mut top = bottom;
        let mut title = block(text, heading, PANEL_HEADING, (x, 0.0, w));
        let title_h = title.rows() as f32 * HEADING_LINE;
        if let Some(body) = body {
            let mut intro = block(text, body, READING_TEXT, (x, 0.0, w));
            let at = top - intro.rows() as f32 * READING_LINE;
            // Without room for everything, the heading matters more.
            if at - 8.0 - title_h >= limit {
                intro.top = at;
                self.intro = Some(intro);
                top = at - 8.0;
            }
        }
        top -= title_h;
        if top < limit {
            return;
        }
        title.top = top;
        self.heading = Some(title);
        top -= 20.0 + INTRO_BUTTERFLY;
        if top >= limit {
            self.butterfly = Some(ButterflyView {
                cx: x + INTRO_BUTTERFLY / 2.0,
                top,
                size: INTRO_BUTTERFLY,
                in_conversation: false,
            });
        }
    }

    /// Before the first message: what Bolt is, and which tabs it can use.
    fn place_start(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let rect = self.rect;
        let hint_h = 56.0;
        let hint_y = self.conversation.bottom() + 8.0 - hint_h;
        self.hint_rect = Some(Rect::new(rect.x, hint_y, rect.w, hint_h));
        // With a connected model, this place says what sharing means.
        let chips: &[&str] = if model.agents_ready {
            ai_chips(state.shared_tabs.len())
        } else {
            &[]
        };
        if chips.is_empty() {
            let hint = if model.agents_ready {
                "It sees nothing until you pick a tab."
            } else if model.pages_ready {
                "Bolt can read and use these pages. What it reads goes to your model’s endpoint."
            } else {
                "It gets only their titles and addresses."
            };
            let at = (rect.x + PADDING, 0.0, rect.w - 2.0 * PADDING);
            let mut hint = block(text, hint, CAPTION_TEXT, at);
            hint.top = hint_y + 29.0 - hint.rows() as f32 * 9.0;
            self.hint = Some(hint);
        } else {
            let mut cx = rect.x + PADDING;
            for label in chips {
                let w = (text.width(label, LABEL) + 28.0).ceil();
                self.chips.push(AiChip {
                    rect: Rect::new(cx, hint_y + 8.0, w, 44.0),
                    label: (*label).to_string(),
                });
                cx += w + 8.0;
            }
        }

        // Six tabs at most, fewer when the window is short, and always the one on screen.
        let room = hint_y - self.header.bottom() - QUESTION_HEIGHT;
        let fits = ((room / ROW_HEIGHT).max(0.0) as usize).min(6);
        let mut open_tabs: Vec<_> = model.tabs.iter().filter(|t| t.url != NEW_TAB_URL).collect();
        let active = open_tabs
            .iter()
            .position(|t| Some(t.id) == model.active_tab);
        if let Some(active) = active.filter(|at| *at >= fits && fits > 0) {
            open_tabs.swap(active, fits - 1);
        }
        open_tabs.truncate(fits);
        let list_h = open_tabs.len() as f32 * ROW_HEIGHT;
        let mut ry = hint_y - list_h;
        let question = ry - QUESTION_HEIGHT;
        if fits > 0 {
            self.question_top = Some(question);
        }
        for tab in open_tabs {
            let row_rect = Rect::new(rect.x + 6.0, ry, rect.w - 12.0, ROW_HEIGHT);
            let host_str = host(&tab.url).to_string();
            let host_w = text.width(&host_str, LABEL);
            let title_room = (row_rect.w - 28.0 - 26.0 - 24.0 - host_w - 8.0).max(60.0);
            let title = text.fit(tab_title(tab), LABEL, title_room);
            self.check_rows.push(AiCheckRow {
                tab_id: tab.id,
                rect: row_rect,
                icon: site_icon(&tab.url),
                title,
                host: host_str,
                checked: state.shared_tabs.contains(&tab.id),
            });
            ry += ROW_HEIGHT;
        }

        let (heading, body) = if state.had_task && model.agents_ready {
            ("What should Bolt take care of?", None)
        } else if state.had_task {
            ("What would you like to ask?", None)
        } else if !model.agents_ready {
            (
                "Meet Bolt, your browsing companion",
                Some(if model.pages_ready {
                    "Ask it anything, or hand it something to do on a page you share. Watch it \
                     on sites that matter, and stop it at any time."
                } else {
                    "Ask it anything. This model can’t use web pages, so paste in any text it \
                     should see."
                }),
            )
        } else {
            (
                "Meet Bolt, your browsing companion",
                Some(
                    "Hand over a task and Bolt’s agents work in the tabs you pick. \
                     Watch, steer or stop them at any time.",
                ),
            )
        };
        self.place_intro(heading, body, question - 20.0, text);
    }

    /// Place everything in the conversation below `top`, returning where it ends.
    fn place_conversation(&mut self, state: &UiState, text: &mut TextEngine, top: f32) -> f32 {
        self.message_layouts.clear();
        self.tasks.clear();
        self.notice_views.clear();
        self.status_y = None;
        let mut y = top;
        for index in 0..=state.conversation.len() {
            for task in state.tasks.iter().filter(|task| task.after == index) {
                y = self.place_task(task, text, y);
            }
            if state.conversation.len() > index {
                y = self.place_message(index, state, text, y);
            }
        }
        if state.ai_status != AiStatus::Idle {
            self.status_y = Some(y);
            y += 32.0;
        }
        if state.ai_status.is_composing() {
            // The butterfly stands beside the status, which moves to its middle.
            self.butterfly = Some(ButterflyView {
                cx: self.conversation.x + PERCHED_BUTTERFLY / 2.0,
                top: y - 32.0,
                size: PERCHED_BUTTERFLY,
                in_conversation: true,
            });
            self.status_y = Some(y - 32.0 + (PERCHED_BUTTERFLY - READING_LINE) / 2.0);
            y += PERCHED_BUTTERFLY - 16.0;
        }
        for notice in &state.ai_notices {
            y = self.place_notice(notice, text, y);
        }
        y
    }

    fn place_message(
        &mut self,
        index: usize,
        state: &UiState,
        text: &mut TextEngine,
        top: f32,
    ) -> f32 {
        let area = self.conversation;
        let message = &state.conversation[index];
        let mut layout = AiMessageLayout {
            top,
            from_user: message.from_user,
            ..AiMessageLayout::default()
        };
        let mut y = top;
        if message.from_user {
            // How far the bubble reaches to the left is only measured if it can be seen.
            let at = (area.x, y + 10.0, BUBBLE_TEXT_WIDTH);
            layout.text = block(text, &message.text, MESSAGE_TEXT, at);
            y += layout.text.rows() as f32 * READING_LINE + 20.0 + 16.0;
            if !message.attachments.is_empty() {
                let names = format!("With {}", message.attachments.join(", "));
                layout.files = Some(text.fit(&names, CAPTION_TEXT, area.w - 24.0));
                y += 24.0;
            }
        } else {
            layout.answer = RichBlock {
                x: area.x,
                top: y,
                text: text.rich(&message.text, area.w),
            };
            // Where the words will be, there is room for a line already.
            y += layout.answer.text.height.max(READING_LINE) + 16.0;

            if let Some(quote) = &message.quote {
                let at = (area.x + 16.0, y + 14.0, area.w - 32.0);
                let words = block(text, &quote.quote, READING_TEXT, at);
                let card_h = 14.0 + words.rows() as f32 * READING_LINE + 10.0 + 16.0 + 12.0;
                layout.quote = Some(AiQuoteView {
                    rect: Rect::new(area.x, y, area.w, card_h),
                    quote: words,
                    tab_id: quote.tab_id,
                    tab_title: quote.tab_title.clone(),
                    icon: site_icon(&quote.url),
                });
                y += card_h + 16.0;
            }

            if let Some(follow) = &message.follow_up {
                let follow = block(text, follow, MESSAGE_TEXT, (area.x, y, area.w));
                y += follow.rows() as f32 * READING_LINE + 16.0;
                layout.follow_up = Some(follow);
            }

            if message.show_actions {
                let reminder = if message.quote.is_some() {
                    "AI can get things wrong. Check the page."
                } else {
                    "AI can get things wrong."
                };
                layout.reminder = Some((reminder, y));
                y += 18.0;
                let copy_rect = Rect::new(area.x - 12.0, y, 84.0, 44.0);
                layout.copy_rect = Some(copy_rect);
                // Only the newest answer can be replaced.
                if index + 1 == state.conversation.len() && !message.is_final {
                    layout.retry_rect = Some(Rect::new(copy_rect.right(), y, 106.0, 44.0));
                }
                y += 52.0;
            }
        }
        layout.bottom = y;
        self.message_layouts.push(layout);
        y
    }

    fn place_task(&mut self, task: &Task, text: &mut TextEngine, top: f32) -> f32 {
        let area = self.conversation;
        let mut view = TaskView::default();
        let mut y = top;
        for _ in &task.agents {
            view.agents.push(Rect::new(area.x, y, area.w, AGENT_ROW));
            y += AGENT_ROW;
        }
        if !task.steps.is_empty() {
            y += 8.0;
            let h = STEPS_TOP + task.steps.len() as f32 * STEP_ROW + 8.0;
            view.card = Rect::new(area.x, y, area.w, h);
            for index in 0..task.steps.len() {
                let at = STEPS_TOP + index as f32 * STEP_ROW;
                view.steps
                    .push(view.card.child(16.0, at, area.w - 32.0, STEP_ROW));
            }
            y += h + 8.0;
        }
        for _ in &task.files {
            view.files.push(Rect::new(area.x, y, area.w, FILE_CARD));
            y += FILE_CARD + 8.0;
        }
        if let Some(result) = &task.result {
            y += 4.0;
            let result = text.rich(result, area.w);
            let height = result.height;
            view.result = Some(RichBlock {
                x: area.x,
                top: y,
                text: result,
            });
            y += height;
        }
        self.tasks.push(view);
        y + 16.0
    }

    fn place_notice(&mut self, notice: &AiNotice, text: &mut TextEngine, y: f32) -> f32 {
        let area = self.conversation;
        let (title, body, actions): (String, &str, &[&'static str]) = match notice {
            AiNotice::TabClosed { title, .. } => (
                format!("You closed {title}"),
                "Bolt answered from the tab that is still open.",
                &["Open it again"],
            ),
            AiNotice::SignedOut { title, .. } => (
                format!("Couldn’t read {title}"),
                "That tab is asking you to sign in. Sign in there, then try again.",
                &["Go to the tab", "Try again"],
            ),
            AiNotice::Failed {
                title,
                detail,
                needs_edit,
            } => (
                title.clone(),
                detail,
                if *needs_edit {
                    &["Edit connection", "Try again"]
                } else {
                    &["Try again"]
                },
            ),
            AiNotice::ConnectionLost => (
                "The answer stopped halfway".to_string(),
                "The connection dropped. What arrived is still here.",
                &["Try again"],
            ),
        };
        let at = (area.x + 16.0, y + 38.0, area.w - 32.0);
        let body = block(text, body, READING_TEXT, at);
        let card_h = 14.0 + 21.0 + body.rows() as f32 * READING_LINE + 44.0 + 8.0;
        let card = Rect::new(area.x, y, area.w, card_h);
        let mut ax = card.x + 16.0;
        let ay = card.bottom() - 32.0;
        let mut action_views = Vec::new();
        for &action in actions {
            let aw = text.width(action, LABEL).ceil();
            let hit = Rect::new(ax - 6.0, ay - 12.0, aw + 12.0, 40.0);
            action_views.push((hit, action));
            ax += aw + 20.0;
        }
        self.notice_views.push(AiNoticeView {
            rect: card,
            title,
            body,
            actions: action_views,
        });
        y + card_h + 12.0
    }

    /// Pin the approval card with its bottom edge at `bottom`, returning its top.
    ///
    /// Its buttons always show. Text that doesn't fit scrolls: the details, or the whole of it where
    /// the title leaves no room for them. In a crowded panel the shared tabs, the butterfly and the
    /// note make way.
    fn place_approval(&mut self, state: &UiState, text: &mut TextEngine, mut bottom: f32) -> f32 {
        let Some(card) = &state.card else {
            return bottom;
        };
        let title_lines = card.title.ranges.len() as f32 * READING_LINE;
        let title_h = title_lines + TITLE_GAP;
        let detail_h = card.detail.ranges.len() as f32 * READING_LINE;
        let least = title_h + detail_h.min(MIN_DETAIL);
        let limit = self.header.bottom() + 8.0 + CARD_TOP + CARD_BOTTOM;
        if bottom - limit < least {
            self.docked_tabs.clear();
            self.add_tab = None;
            self.butterfly = None;
            self.note = None;
            bottom = self.composer.y - 8.0;
        }
        let room = bottom - limit;
        let title_scrolls = room < least;
        let (fixed, content, shown) = if title_scrolls {
            // Without a gap, so that all lines are cut in the same way.
            let all = title_lines + detail_h;
            (0.0, all, cut_height(all, room))
        } else {
            let most = MAX_DETAIL.min(room - title_h);
            (title_h, detail_h, cut_height(detail_h, most))
        };

        let h = CARD_TOP + fixed + shown + CARD_BOTTOM;
        let rect = Rect::new(self.composer.x, bottom - h, self.composer.w, h);
        let area = rect.child(
            CARD_PADDING,
            CARD_TOP + fixed,
            rect.w - 2.0 * CARD_PADDING,
            shown,
        );
        let max_scroll = (content - shown).max(0.0);
        // By whole lines, which keeps the last one cut until the end.
        let scroll = if card.scroll >= max_scroll - 0.5 {
            max_scroll
        } else {
            ((card.scroll / READING_LINE).round() * READING_LINE).clamp(0.0, max_scroll)
        };
        let title_top = if title_scrolls {
            area.y - scroll
        } else {
            rect.y + CARD_TOP
        };
        let detail_top = if title_scrolls {
            title_top + title_lines
        } else {
            area.y - scroll
        };
        let lines = |top: f32, text: &Rc<Wrapped>| TextBlock {
            x: area.x,
            top,
            text: Rc::clone(text),
        };

        let decline_w = (text.width("Not yet", BODY_TEXT) + 32.0).ceil();
        let more_w = text.width(MORE_BELOW, CAPTION_TEXT).ceil();
        let confirm_w = area.w - 8.0 - decline_w - 12.0 - more_w;
        let confirm = text.fit(&card.approval.confirm, BODY_TEXT, confirm_w - 36.0);
        let submit_w = (text.width(&confirm, BODY_TEXT) + 36.0).ceil();
        let submit = Rect::new(area.x, rect.bottom() - 8.0 - 44.0, submit_w, 44.0);
        self.approval = Some(ApprovalView {
            id: card.approval.id,
            rect,
            title: lines(title_top, &card.title),
            detail: lines(detail_top, &card.detail),
            text: area,
            title_scrolls,
            scroll,
            max_scroll,
            confirm,
            submit,
            decline: Rect::new(submit.right() + 8.0, submit.y, decline_w, 44.0),
            more_below: (scroll < max_scroll - 0.5)
                .then(|| Rect::new(area.right() - more_w, submit.y + 13.0, more_w, 18.0)),
        });
        rect.y - 8.0
    }

    /// The form that connects a model, under an introduction.
    fn place_connect(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let (x, w) = (self.rect.x + PADDING, self.rect.w - 2.0 * PADDING);
        let form = ConnectView::build((x, self.rect.bottom() - 14.0, w), model, state, text);
        let (heading, body) = if state.connect.editing {
            ("Edit Bolt’s connection", None)
        } else {
            (
                "Meet Bolt, your browsing companion",
                Some(
                    "Connect it to a model through any OpenAI-compatible endpoint. \
                     Your key stays on this PC.",
                ),
            )
        };
        self.place_intro(heading, body, form.top() - 20.0, text);
        self.connect = Some(form);
    }

    /// The conversation, scrolled to the newest entry unless the person scrolled away.
    fn place_scrolled_conversation(&mut self, state: &UiState, text: &mut TextEngine) {
        let area = self.conversation;
        let height = self.place_conversation(state, text, area.y) - area.y;
        self.max_scroll = (height - area.h).max(0.0);
        self.scroll = state
            .ai_scroll
            .map_or(self.max_scroll, |at| at.clamp(0.0, self.max_scroll));
        if self.scroll > 0.0 {
            self.place_conversation(state, text, area.y - self.scroll);
        }
    }
}

impl Scene {
    pub(super) fn place_ai(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let Some(mut panel) = self.ai.take() else {
            return;
        };
        let rect = panel.rect;
        panel.connected = model.ai_connected;
        panel.status = state.ai_status;
        panel.place_header(model, state, text);
        if state.connect.is_shown(model) {
            panel.place_connect(model, state, text);
            self.add_ai_regions(&panel, model, state);
            self.ai = Some(panel);
            return;
        }
        panel.place_composer(model, state, text);

        // From the chat bar up: tabs and butterfly, a note, the approval card, then content.
        let mut bottom = panel.composer.y;
        panel.place_docked_tabs(model, state, text);
        bottom = bottom.min(panel.docked_strip.y);
        if !state.tasks.is_empty() {
            let top = panel.composer.y - PERCHED_BUTTERFLY + 1.0;
            panel.butterfly = Some(ButterflyView {
                cx: panel.composer.right() - 14.0 - PERCHED_BUTTERFLY / 2.0,
                top,
                size: PERCHED_BUTTERFLY,
                in_conversation: false,
            });
            bottom = bottom.min(top - 4.0);
        }
        if let Some(note) = &state.composer_note {
            let at = (panel.composer.x, 0.0, panel.composer.w);
            let mut note = block(text, note, CAPTION_TEXT, at);
            bottom -= note.rows() as f32 * 18.0 + 8.0;
            note.top = bottom;
            panel.note = Some(note);
        }
        bottom = panel.place_approval(state, text, bottom);
        let content_top = panel.header.bottom();
        panel.conversation = Rect::new(
            rect.x + PADDING,
            content_top + 8.0,
            rect.w - 2.0 * PADDING,
            (bottom - content_top - 16.0).max(0.0),
        );

        if state.shows_chats(model) {
            panel.place_chats(model, state, text);
        } else if state.has_conversation() {
            panel.place_scrolled_conversation(state, text);
        } else {
            panel.place_start(model, state, text);
        }

        self.add_ai_regions(&panel, model, state);
        self.ai = Some(panel);
    }

    /// Register what can be clicked, focused, or announced, in tab order.
    fn add_ai_regions(&mut self, panel: &AiPanel, model: &UiModel, state: &UiState) {
        self.regions.push(Region {
            target: None,
            rect: panel.rect,
            role: Role::Pane,
            label: "Bolt".to_string(),
            enabled: true,
            selected: None,
        });
        if let Some(rect) = panel.menu {
            let name = model.assistant.as_ref().map(|info| info.model.as_str());
            let label = format!("Bolt’s model, {}", name.unwrap_or_default());
            self.add(Target::AiMenu, rect, Role::Button, label);
        }
        for button in &panel.header_buttons {
            let label = match button.label {
                "Pause" => "Pause Bolt’s agents",
                "Resume" => "Resume Bolt’s agents",
                "Stop" => "Stop this task",
                "Chats" => "Saved chats",
                "Back" => "Back to the current chat",
                label => label,
            };
            self.add(button.target, button.rect, Role::Button, label);
        }
        self.add(Target::CloseAi, panel.close, Role::Button, "Close Bolt");
        if panel.connect.is_some() {
            self.add(Target::AiPanel, panel.rect, Role::Pane, "Bolt");
            self.add_connect_regions(panel);
            return;
        }
        for row in &panel.check_rows {
            self.add(
                Target::AiTabCheck(row.tab_id),
                row.rect,
                Role::CheckBox,
                format!("Share {}, {}", row.title, row.host),
            );
            self.set_last(true, Some(row.checked));
        }
        for (index, chip) in panel.chips.iter().enumerate() {
            self.add(
                Target::AiSuggestion(index),
                chip.rect,
                Role::Button,
                chip.label.clone(),
            );
        }
        if let Some(list) = &panel.chats {
            self.add_chat_regions(list, panel.conversation, model);
        }
        let clip_visible = |rect: Rect| visible_part(rect, panel.conversation);
        for (index, msg_layout) in panel.message_layouts.iter().enumerate() {
            if let Some(quote) = &msg_layout.quote
                && quote.tab_id.is_some()
                && let Some(rect) = clip_visible(quote.rect)
            {
                self.add(
                    Target::AiQuote(index),
                    rect,
                    Role::Button,
                    format!("Open source tab {}", quote.tab_title),
                );
            }
            if let Some(copy) = msg_layout.copy_rect.and_then(clip_visible) {
                self.add(Target::AiCopy(index), copy, Role::Button, "Copy answer");
            }
            if let Some(retry) = msg_layout.retry_rect.and_then(clip_visible) {
                self.add(Target::AiRetry(index), retry, Role::Button, "Try again");
            }
        }
        for (notice_idx, notice) in panel.notice_views.iter().enumerate() {
            for (action_idx, (action_rect, label)) in notice.actions.iter().enumerate() {
                if let Some(rect) = clip_visible(*action_rect) {
                    self.add(
                        Target::AiNoticeAction(notice_idx, action_idx),
                        rect,
                        Role::Button,
                        *label,
                    );
                }
            }
        }
        for (index, docked) in panel.docked_tabs.iter().enumerate() {
            if docked.tab_id.is_some() || docked.overflow || state.shared_tabs.is_empty() {
                self.add(
                    Target::AiDockedTab(index),
                    docked.rect,
                    Role::Button,
                    docked.full_title.clone(),
                );
            }
            if let (Some(tab_id), Some(remove)) = (docked.tab_id, docked.remove) {
                self.add(
                    Target::AiRemoveTab(tab_id),
                    remove,
                    Role::Button,
                    format!("Stop sharing {}", docked.full_title),
                );
            }
        }
        if let Some(add) = panel.add_tab {
            self.add(Target::AddTab, add, Role::Button, "Add tab");
        }
        self.add_task_regions(panel, model, state);
        self.add_composer_regions(panel, model, state);
    }

    fn add_task_regions(&mut self, panel: &AiPanel, model: &UiModel, state: &UiState) {
        for (task_index, (view, task)) in panel.tasks.iter().zip(&state.tasks).enumerate() {
            for (file_index, (rect, file)) in view.files.iter().zip(&task.files).enumerate() {
                if let Some(rect) = visible_part(*rect, panel.conversation) {
                    self.add(
                        Target::AiTaskFile(task_index, file_index),
                        rect,
                        Role::Button,
                        format!("Open {}, {}", file.name, file.detail),
                    );
                }
            }
        }
        // Here, so that Tab goes on from where the card was.
        self.add(Target::AiPanel, panel.rect, Role::Pane, "Bolt");
        if let (Some(view), Some(card)) = (&panel.approval, &state.card) {
            // The question is part of the label, because the card itself cannot take focus.
            let approval = &card.approval;
            let question = format!("{} {}", approval.title, approval.detail).replace('\n', " ");
            self.add(
                Target::AiApprove(view.id),
                view.submit,
                Role::Button,
                format!("{}. {question}", view.confirm),
            );
            let decline = if model.agents_ready {
                "Not yet. Pauses the task and submits nothing"
            } else {
                "Not yet. Pauses the task without allowing this"
            };
            self.add(
                Target::AiDecline(view.id),
                view.decline,
                Role::Button,
                decline,
            );
        }
    }

    fn add_composer_regions(&mut self, panel: &AiPanel, model: &UiModel, state: &UiState) {
        let voice = state.voice.as_ref().map(|voice| voice.phase);
        let is_answering = state.ai_status.is_answering();
        self.add(
            Target::Prompt,
            panel.composer,
            Role::MultilineTextInput,
            panel.placeholder,
        );
        self.set_last(model.ai_connected && voice.is_none(), None);
        for (index, (chip, file)) in panel.attachments.iter().zip(&state.attachments).enumerate() {
            self.add(
                Target::AiRemoveAttachment(index),
                chip.remove,
                Role::Button,
                format!("Remove {}", file.name),
            );
        }
        if let Some(phase) = voice {
            self.add(
                Target::AiVoiceCancel,
                panel.voice_cancel,
                Role::Button,
                "Cancel recording",
            );
            self.add(
                Target::Send,
                panel.send,
                Role::Button,
                "Done, turn speech into text",
            );
            self.set_last(phase == VoicePhase::Listening, None);
            return;
        }
        self.add(Target::AiAttach, panel.attach, Role::Button, "Attach files");
        self.set_last(model.ai_connected && model.agents_ready, None);
        self.add(Target::AiMic, panel.mic, Role::Button, "Speak to Bolt");
        self.set_last(model.ai_connected && model.voice_ready, None);
        self.add(
            Target::Send,
            panel.send,
            Role::Button,
            if is_answering { "Stop" } else { "Send" },
        );
        self.set_last(panel.send_ready || is_answering, None);
    }
}

/// The part of `rect` inside the scrolling conversation, with room for buttons that overhang it.
pub(super) fn visible_part(rect: Rect, area: Rect) -> Option<Rect> {
    let x = rect.x.max(area.x - 16.0);
    let y = rect.y.max(area.y);
    let right = rect.right().min(area.right() + 16.0);
    let bottom = rect.bottom().min(area.bottom());
    (right > x && bottom > y).then(|| Rect::new(x, y, right - x, bottom - y))
}
