use crate::{
    composer::{ComposerBlockKind, MentionChoice, active_mention_query, wrap_idx},
    state::{ClientStore, ComposerEditorAction, DraftMention},
};
use nsh_base::{
    rich_editor::{
        commands::CommandRegistry,
        extensions::{
            Extension, ExtensionManager, kit,
            markdown::{MarkdownOptions, markdown as markdown_plugins},
        },
        formats::{DocFormat, MarkdownFormat},
        model::{AttrSpec, Attrs, Fragment, MarkSpec, Node, ResolvedPos, Schema, Slice},
        state::{
            ADD_TO_HISTORY, EditorState, EditorStateConfig, KeyEvent as RichKeyEvent, Plugin,
            PluginKey, PluginSpec, Selection, TextSelection, Transaction,
        },
        transform::MarkMatch,
        view::{
            EditorSession, NodeViews, PartStyles, RichEditorChange, RichEditorPastedFiles,
            RichEditorSelection, RichEditorStyles, rich_editor,
        },
    },
    text_view::PartStyle,
};
use nsh_core::{
    element::{LinkedSignal, Style, StyleRefinement, input, linked_signal},
    keymap::When,
    prelude::*,
};
use oarchat_i18n::Locale;
use oarchat_markdown::{ALL_FORMATTING_MODES, MarkdownMode};
use oarchat_protocol::Utf16Offset;
use oarchat_theme::{TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I, oarchat_tooltip, tide_icon,
    ui_pressable, ui_row,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use uuid::Uuid;

const MENTION_SYNC_META: &str = "oarchat_mention_sync";
static NEXT_COMPOSER_EDITOR_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerPluginEvent {
    SlashMove(i32),
    SlashConfirm,
    SlashClose,
    MentionMove(i32),
    MentionConfirm,
    MentionDismiss,
    TogglePreview,
    ToggleMode(MarkdownMode),
    OpenInsertLink,
    EscapeDismiss,
    SendMessage,
    EditLastMessage,
    LargePasteDetected(String),
}

#[derive(Clone, Copy)]
pub struct CompactEditorHandle {
    pub source_ref: ElementRef,
    rich_session: Stored<Option<EditorSession>>,
    rich_sync: Stored<Option<Rc<dyn Fn()>>>,
    ime_commit_pending: Stored<bool>,
}
impl CompactEditorHandle {
    pub fn new() -> Self {
        Self {
            source_ref: element_ref(),
            rich_session: stored(None),
            rich_sync: stored(None),
            ime_commit_pending: stored(false),
        }
    }
    pub(crate) fn bind_rich(self, session: EditorSession, sync: Rc<dyn Fn()>) {
        self.rich_session.replace(Some(session));
        self.rich_sync.replace(Some(sync));
    }
    pub(crate) fn clear_rich(self) {
        self.rich_session.replace(None);
        self.rich_sync.replace(None);
    }
    pub fn focus(self, is_source_mode: bool) {
        if is_source_mode {
            self.source_ref.focus();
        } else if let Some(sess) = self.rich_session.with(|s| s.clone()) {
            sess.focus();
        }
    }
    pub fn commit_ime_and_run(
        self,
        is_source_mode: bool,
        composing: Signal<bool>,
        guard: impl Fn() -> bool + 'static,
        run: impl Fn() + 'static,
    ) {
        let rich_sess = if is_source_mode {
            None
        } else {
            self.rich_session.with(|s| s.clone())
        };
        let sync_fn = if is_source_mode {
            None
        } else {
            self.rich_sync.with(|f| f.clone())
        };
        commit_ime_and_run_inner(
            is_source_mode,
            self.source_ref,
            rich_sess,
            composing,
            self.ime_commit_pending,
            move || {
                if let Some(ref f) = sync_fn {
                    f();
                }
            },
            guard,
            run,
        );
    }
}
impl Default for CompactEditorHandle {
    fn default() -> Self {
        Self::new()
    }
}

type PluginEventHandler = Rc<dyn Fn(ComposerPluginEvent)>;
type ThreadMentionInserter = Rc<dyn Fn(&[MentionChoice])>;
thread_local! {
    static COMPOSER_EVENT_HANDLERS: RefCell<HashMap<u64, PluginEventHandler>> = RefCell::new(HashMap::new());
    static THREAD_MENTION_INSERTERS: RefCell<Vec<(u64, Signal<String>, ThreadMentionInserter)>> = RefCell::new(Vec::new());
}

pub struct ComposerPluginBridge {
    pub is_compact: AtomicBool,
    pub enter_to_send: AtomicBool,
    pub slash_menu_open: AtomicBool,
    pub mention_menu_open: AtomicBool,
    pub emoji_open: AtomicBool,
    pub has_edit_or_quote: AtomicBool,
    pub allow_quick_edit_up: AtomicBool,
    pub is_editing: AtomicBool,
    pub max_message_chars: std::sync::atomic::AtomicUsize,
    pub mention_index: Mutex<Arc<crate::state::MentionNameIndex>>,
}

impl ComposerPluginBridge {
    pub fn new(is_compact: bool, enter_to_send: bool) -> Self {
        Self {
            is_compact: AtomicBool::new(is_compact),
            enter_to_send: AtomicBool::new(enter_to_send),
            slash_menu_open: AtomicBool::new(false),
            mention_menu_open: AtomicBool::new(false),
            emoji_open: AtomicBool::new(false),
            has_edit_or_quote: AtomicBool::new(false),
            allow_quick_edit_up: AtomicBool::new(false),
            is_editing: AtomicBool::new(false),
            max_message_chars: std::sync::atomic::AtomicUsize::new(
                crate::state::DEFAULT_MAX_MESSAGE_CHARS,
            ),
            mention_index: Mutex::new(Arc::new(crate::state::MentionNameIndex::default())),
        }
    }
    pub fn sync_mention_index(&self, idx: Arc<crate::state::MentionNameIndex>) {
        if let Ok(mut g) = self.mention_index.lock() {
            *g = idx;
        }
    }
}

struct OarChatComposerPlugin {
    editor_id: u64,
    bridge: Arc<ComposerPluginBridge>,
}

macro_rules! ce_fns {
    ($(impl $ty:ident { $($(#[$mm:meta])* $vis:vis fn $mn:ident($($ma:tt)*) $(-> $mr:ty)? => $mb:expr;)+ })* fns { $($(#[$fm:meta])* $fv:vis fn $fn_n:ident($($fa:tt)*) $(-> $fr:ty)? => $fb:expr;)+ }) => {
        $(impl $ty { $($(#[$mm])* $vis fn $mn($($ma)*) $(-> $mr)? { $mb })+ })*
        $($(#[$fm])* $fv fn $fn_n($($fa)*) $(-> $fr)? { $fb })+
    };
}

impl PluginSpec for OarChatComposerPlugin {
    fn key(&self) -> PluginKey {
        PluginKey::new("oarchat_composer")
    }
    fn append_transaction(
        &self,
        trs: &[Transaction],
        _old: &EditorState,
        new: &EditorState,
    ) -> Option<Transaction> {
        if trs.iter().any(|t| t.get_meta(MENTION_SYNC_META).is_some())
            || !trs.iter().any(|t| t.doc_changed())
        {
            return None;
        }
        sync_mention_marks_transaction(new, &self.bridge)
    }
    fn handle_text_input(
        &self,
        state: &EditorState,
        from: usize,
        to: usize,
        text: &str,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        try_task_list_upgrade(state, from, to, text, dispatch)
            || try_bold_italic_rule(state, from, to, text, dispatch)
    }
    fn handle_key_down(
        &self,
        state: &EditorState,
        ev: &RichKeyEvent,
        _dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        handle_plugin_key(self.editor_id, &self.bridge, state, ev)
    }
    fn clipboard_text_parser(
        &self,
        state: &EditorState,
        text: &str,
        _context: &ResolvedPos,
        plain: bool,
    ) -> Option<Slice> {
        if plain {
            return None;
        }
        // Smart paste-URL-over-selection: pasting a single http(s):// or www. URL
        // onto non-empty selected text converts it into a Markdown link atomically.
        let sel = state.selection();
        if !sel.empty() && !is_in_node_type(state, "codeBlock") {
            let trimmed = text.trim();
            let looks_like_url = (trimmed.len() >= 7
                && (trimmed
                    .get(..8)
                    .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
                    || trimmed
                        .get(..7)
                        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
                    || trimmed
                        .get(..4)
                        .is_some_and(|p| p.eq_ignore_ascii_case("www."))))
                && !trimmed.chars().any(char::is_whitespace);
            if looks_like_url
                && let Some(href) = crate::link_preview::normalize_user_link_input(trimmed)
                && let Some(lty) = state.schema().mark_type("link")
            {
                let selected = state
                    .doc()
                    .text_between(sel.from(), sel.to(), Some(" "), None);
                if !selected.trim().is_empty() && selected.trim() != href {
                    let mut attrs = Attrs::new();
                    attrs.insert("href".to_string(), Value::from(href));
                    if let Ok(lm) = lty.create(Some(attrs)) {
                        let mut marks: Vec<_> = sel
                            .resolved_from()
                            .marks()
                            .into_iter()
                            .filter(|m| m.ty.name() != "link")
                            .collect();
                        marks.push(lm);
                        return Some(Slice::new(
                            Fragment::from(vec![state.schema().text(&selected, marks)]),
                            0,
                            0,
                        ));
                    }
                }
            }
        }
        let max_chars = self.bridge.max_message_chars.load(Ordering::Relaxed);
        if !self.bridge.is_editing.load(Ordering::Relaxed) && text.chars().count() > max_chars {
            let _ = emit_plugin_event(
                self.editor_id,
                ComposerPluginEvent::LargePasteDetected(text.to_string()),
            );
            return Some(Slice::new(Fragment::empty(), 0, 0));
        }
        if oarchat_markdown::should_suggest_code_attachment(text) {
            let _ = emit_plugin_event(
                self.editor_id,
                ComposerPluginEvent::LargePasteDetected(text.to_string()),
            );
            return None;
        }
        if !is_in_node_type(state, "codeBlock")
            && let Some(md_table) = oarchat_markdown::tsv_or_csv_to_markdown_table(text)
            && let Ok(doc) = MarkdownFormat::default().parse(state.schema(), &md_table)
        {
            return Some(Slice::new(doc.content().clone(), 0, 0));
        }
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerCaretSnap {
    pub in_code_block: bool,
    pub in_table: bool,
    pub show_bubble: bool,
    pub slash_query: Option<(usize, usize, String)>,
    pub mention_query: Option<(usize, String)>,
}

#[derive(Clone)]
pub struct ComposerRichHandle {
    pub editor_id: u64,
    pub session: EditorSession,
    pub commands: Arc<CommandRegistry>,
    pub schema: Schema,
    pub bridge: Arc<ComposerPluginBridge>,
    pub rev: Signal<u64>,
    pub last_synced_md: Signal<String>,
    pub caret_snap: Memo<ComposerCaretSnap>,
    pub in_code_block_memo: Memo<bool>,
    pub in_table_memo: Memo<bool>,
    pub show_bubble_memo: Memo<bool>,
    pub slash_query_memo: Memo<Option<(usize, usize, String)>>,
    pub mention_query_memo: Memo<Option<(usize, String)>>,
}

ce_fns! {
    impl ComposerRichHandle {
        pub fn new(initial_md: &str, is_compact: bool, enter_to_send: bool) -> Self => {
            let editor_id = NEXT_COMPOSER_EDITOR_ID.fetch_add(1, Ordering::Relaxed);
            let bridge = Arc::new(ComposerPluginBridge::new(is_compact, enter_to_send));
            let pb = bridge.clone();
            let starter = kit::starter_kit().configure(json!({
                "trailingNode": false, "typography": false, "underline": false, "highlight": false,
                "subscript": false, "superscript": false, "textStyle": false, "textAlign": false, "image": false,
                "codeBlock": { "enableTabIndentation": true, "tabSize": 4, "exitOnTripleEnter": true, "exitOnArrowDown": true, "exitOnArrowUp": true }
            }));
            let md_ext = Extension::new("oarchatMarkdown").add_plugins(|_| markdown_plugins(MarkdownOptions::default()));
            let comp_ext = Extension::new("oarchatComposer").with_priority(200).add_plugins(move |_| {
                vec![Arc::new(OarChatComposerPlugin { editor_id, bridge: pb.clone() }) as Plugin]
            });
            let mgr = ExtensionManager::with_core(vec![starter, kit::table_kit(), mention_mark_extension(), md_ext, comp_ext])
                .expect("OarChat composer ExtensionManager schema must be valid");
            let (schema, commands, plugins) = (mgr.schema().clone(), mgr.commands().clone(), mgr.plugins());
            let doc = (!initial_md.trim().is_empty()).then(|| MarkdownFormat::default().parse(&schema, initial_md).ok()).flatten();
            let mut cfg = EditorStateConfig::new(schema.clone()).plugins(plugins);
            if let Some(d) = doc {
                let sel = Selection::at_end(&d);
                cfg = cfg.doc(d).selection(sel);
            }
            let session = EditorSession::new(EditorState::create(cfg).expect("initial composer EditorState must be valid"), NodeViews::new());
            let init_md = serialize_doc_to_markdown(session.state().doc());
            let rev = signal(0u64);
            let snap_sess = session.clone();
            let caret_snap = computed(move || {
                let _ = rev.get();
                compute_caret_snap(&snap_sess.state())
            });
            let in_code_block_memo = computed(move || caret_snap.with(|s| s.in_code_block));
            let in_table_memo = computed(move || caret_snap.with(|s| s.in_table));
            let show_bubble_memo = computed(move || caret_snap.with(|s| s.show_bubble));
            let slash_query_memo = computed(move || caret_snap.with(|s| s.slash_query.clone()));
            let mention_query_memo = computed(move || caret_snap.with(|s| s.mention_query.clone()));
            Self {
                editor_id,
                session,
                commands,
                schema,
                bridge,
                rev,
                last_synced_md: signal(init_md),
                caret_snap,
                in_code_block_memo,
                in_table_memo,
                show_bubble_memo,
                slash_query_memo,
                mention_query_memo,
            }
        };
        pub fn bump_rev(&self) => self.rev.set(self.rev.get_untracked().wrapping_add(1));
        pub fn to_markdown(&self) -> String => serialize_doc_to_markdown(self.session.state().doc());
        pub fn sync_to_store(&self, store: ClientStore) -> String => {
            let (md, sel) = (self.to_markdown(), self.selected_plain_text());
            let changed = store.composer_draft.with_untracked(|prev| prev != &md);
            batch(|| {
                self.last_synced_md.set(md.clone());
                if changed {
                    if !store.composer_mentions.with_untracked(Vec::is_empty) {
                        store.composer_draft.with_untracked(|prev| {
                            store.composer_mentions.update(|ms| {
                                crate::composer::reconcile_draft_mentions_for_edit(prev, &md, ms);
                            });
                        });
                    }
                    if store.editing_message_id.get_untracked().is_none() {
                        store.draft_dirty.replace(true);
                    }
                    store.composer_draft.set(md.clone());
                }
                if store.composer_selected_text.with_untracked(|c| c != &sel) {
                    store.composer_selected_text.set(sel);
                }
                self.bump_rev();
            });
            md
        };
        pub fn set_from_markdown(&self, md: &str) => {
            let Some(new_doc) = MarkdownFormat::default().parse(&self.schema, md).ok() else { return; };
            let st = self.session.state();
            if st.doc().eq(&new_doc) {
                self.last_synced_md.set(md.to_string());
                return;
            }
            let mut tr = st.tr();
            if tr.replace_with(0, st.doc().content().size(), new_doc.content().clone()).is_ok() {
                let sel = Selection::at_end(tr.doc());
                tr.set_selection(sel);
                tr.set_meta(ADD_TO_HISTORY, Value::Bool(false));
                let _ = self.session.dispatch(tr);
                self.last_synced_md.set(self.to_markdown());
                self.bump_rev();
            }
        };
        pub fn run_named(&self, name: &str, args: Value) -> bool => {
            self.commands.make(name, &args, &self.schema).is_ok_and(|cmd| self.session.run(&cmd))
        };
        pub fn selected_plain_text(&self) -> String => {
            let st = self.session.state();
            let sel = st.selection();
            if sel.empty() { String::new() } else { st.doc().text_between(sel.from(), sel.to(), Some("\n"), None) }
        };
        pub fn mode_bit(mode: MarkdownMode) -> u16 => 1u16 << (mode as u8);
        pub fn active_modes_mask(&self) -> u16 => {
            let _ = self.rev.get();
            ALL_FORMATTING_MODES.into_iter().fold(0u16, |m, mode| {
                m | if self.mode_active_raw(mode) { Self::mode_bit(mode) } else { 0 }
            })
        };
        fn mode_active_raw(&self, mode: MarkdownMode) -> bool => match mode {
            MarkdownMode::Bold => self.session.is_active(Some("bold"), None),
            MarkdownMode::Italic => self.session.is_active(Some("italic"), None),
            MarkdownMode::Strike => self.session.is_active(Some("strike"), None),
            MarkdownMode::Heading => self.session.is_active(Some("heading"), None),
            MarkdownMode::Link => self.session.is_active(Some("link"), None),
            MarkdownMode::Code => self.session.is_active(Some("code"), None) || self.session.is_active(Some("codeBlock"), None),
            MarkdownMode::Quote => self.session.is_active(Some("blockquote"), None),
            MarkdownMode::Ul => self.session.is_active(Some("bulletList"), None),
            MarkdownMode::Ol => self.session.is_active(Some("orderedList"), None),
        };
        pub fn is_mode_active(&self, mode: MarkdownMode) -> bool => {
            let _ = self.rev.get();
            self.mode_active_raw(mode)
        };
        pub fn is_caret_in_code_block(&self) -> bool => self.in_code_block_memo.get();
        pub fn active_slash_query_at_caret(&self) -> Option<(usize, usize, String)> => {
            self.slash_query_memo.get()
        };
        pub fn active_mention_at_caret(&self) -> Option<(usize, String)> => {
            self.mention_query_memo.get()
        };
        pub fn should_show_bubble_menu(&self, is_compact: bool) -> bool => {
            if is_compact { false } else { self.show_bubble_memo.get() }
        };
        pub fn apply_mode(&self, mode: MarkdownMode, store: ClientStore) => {
            if mode == MarkdownMode::Link {
                crate::composer::open_insert_link_dialog(store);
                return;
            }
            self.apply_mode_raw(mode);
            self.session.focus();
            self.sync_to_store(store);
        };
        pub fn apply_mode_for_draft(&self, mode: MarkdownMode, draft: Signal<String>) => {
            if mode == MarkdownMode::Link {
                return;
            }
            self.apply_mode_raw(mode);
            self.session.focus();
            self.sync_to_draft(draft);
        };
        fn apply_mode_raw(&self, mode: MarkdownMode) => {
            match mode {
                MarkdownMode::Bold => { self.run_named("toggleBold", json!({})); }
                MarkdownMode::Italic => { self.run_named("toggleItalic", json!({})); }
                MarkdownMode::Strike => { self.run_named("toggleStrike", json!({})); }
                MarkdownMode::Heading => { self.run_named("toggleHeading", json!({ "level": 3 })); }
                MarkdownMode::Code => {
                    let blk = is_in_node_type(&self.session.state(), "codeBlock") || self.selected_plain_text().contains('\n');
                    self.run_named(if blk { "toggleCodeBlock" } else { "toggleCode" }, json!({}));
                }
                MarkdownMode::Quote => { self.run_named("toggleBlockquote", json!({})); }
                MarkdownMode::Ul => { self.run_named("toggleBulletList", json!({})); }
                MarkdownMode::Ol => { self.run_named("toggleOrderedList", json!({})); }
                MarkdownMode::Link => {}
            }
        };
        pub fn is_in_code_block(&self) -> bool => self.in_code_block_memo.get();
        pub fn active_code_block_language(&self) -> Option<String> => {
            let _ = self.rev.get();
            let st = self.session.state();
            let rp = st.selection().resolved_from();
            let d = (1..=rp.depth).rev().find(|&d| rp.node(d).ty().name() == "codeBlock")?;
            rp.node(d)
                .attrs()
                .get("language")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        pub fn set_code_block_language(&self, lang: Option<&str>, store: ClientStore) => {
            if self.set_code_block_language_raw(lang) {
                self.session.focus();
                self.sync_to_store(store);
            }
        };
        pub fn set_code_block_language_for_draft(&self, lang: Option<&str>, draft: Signal<String>) => {
            if self.set_code_block_language_raw(lang) {
                self.session.focus();
                self.sync_to_draft(draft);
            }
        };
        fn set_code_block_language_raw(&self, lang: Option<&str>) -> bool => {
            let st = self.session.state();
            let rp = st.selection().resolved_from();
            let Some(d) = (1..=rp.depth).rev().find(|&d| rp.node(d).ty().name() == "codeBlock") else { return false; };
            let pos = rp.before(d);
            let val = lang.map(str::trim).filter(|s| !s.is_empty()).map_or(Value::Null, Value::from);
            let mut tr = st.tr();
            if tr.set_node_attribute(pos, "language", val).is_ok() {
                tr.scroll_into_view();
                let _ = self.session.dispatch(tr);
                return true;
            }
            false
        };
        pub fn exit_code_block(&self, store: ClientStore) => {
            if self.exit_code_block_raw() {
                self.session.focus();
                self.sync_to_store(store);
            }
        };
        pub fn exit_code_block_for_draft(&self, draft: Signal<String>) => {
            if self.exit_code_block_raw() {
                self.session.focus();
                self.sync_to_draft(draft);
            }
        };
        fn exit_code_block_raw(&self) -> bool => {
            let st = self.session.state();
            let rp = st.selection().resolved_from();
            let Some(d) = (1..=rp.depth).rev().find(|&d| rp.node(d).ty().name() == "codeBlock") else { return false; };
            let Some(pty) = self.schema.node_type("paragraph") else { return false; };
            let Ok(para) = pty.create(None, Fragment::empty(), Vec::new()) else { return false; };
            let after_cb = rp.after(d);
            let mut tr = st.tr();
            if tr.insert(after_cb, Fragment::from(vec![para])).is_ok() {
                let sel = TextSelection::create(tr.doc(), after_cb + 1, None);
                tr.set_selection(sel);
                tr.scroll_into_view();
                let _ = self.session.dispatch(tr);
                return true;
            }
            false
        };
        pub fn is_in_table(&self) -> bool => self.in_table_memo.get();
        pub fn run_table_command(&self, cmd: &str, store: ClientStore) => {
            if self.run_named(cmd, json!({})) {
                self.session.focus();
                self.sync_to_store(store);
            }
        };
        pub fn run_table_command_for_draft(&self, cmd: &str, draft: Signal<String>) => {
            if self.run_named(cmd, json!({})) {
                self.session.focus();
                self.sync_to_draft(draft);
            }
        };
        pub fn sync_to_draft(&self, draft: Signal<String>) => {
            let md = self.to_markdown();
            batch(|| {
                self.last_synced_md.set(md.clone());
                if draft.with_untracked(|c| c != &md) { draft.set(md); }
                self.bump_rev();
            });
        };
        fn insert_mention_into_session(&self, label: &str) -> bool => {
            let st = self.session.state();
            let sel = st.selection();
            let (from, to) = (sel.from(), sel.to());
            let Ok(rp) = st.doc().resolve(from) else { return false; };
            if !rp.parent().is_textblock() { return false; }
            let before_from = st.doc().text_between(rp.start(rp.depth), from, Some("\n"), Some("\u{FFFC}"));
            let clean_label = crate::composer::sanitize_wysiwyg_mention_label(label);
            let ins = format!("@{clean_label}");
            let mut tr = st.tr();
            if from == to && let Some((at_b, _)) = active_mention_query(&before_from) {
                let rep_from = from.saturating_sub(before_from[at_b..].encode_utf16().count());
                tr.insert_text(&format!("{ins} "), Some(rep_from), Some(to));
            } else {
                let needs_sp = before_from
                    .chars()
                    .next_back()
                    .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}' | '\u{FFFC}'));
                let text = if needs_sp { format!(" {ins} ") } else { format!("{ins} ") };
                tr.insert_text(&text, Some(from), Some(to));
            }
            tr.scroll_into_view();
            let _ = self.session.dispatch(tr);
            true
        };
        pub fn apply_mention_to_draft(&self, label: &str, draft: Signal<String>) => {
            if self.insert_mention_into_session(label) {
                self.session.focus();
                self.sync_to_draft(draft);
            }
        };
        pub fn apply_mentions_to_draft(&self, labels: &[&str], draft: Signal<String>) => {
            let mut inserted = false;
            for label in labels {
                inserted |= self.insert_mention_into_session(label);
            }
            if inserted {
                self.session.focus();
                self.sync_to_draft(draft);
            }
        };
        pub fn apply_block(&self, kind: ComposerBlockKind, store: ClientStore) => {
            if let Some((sf, ct, _)) = self.active_slash_query_at_caret() {
                let st = self.session.state();
                if let Ok(rp) = st.doc().resolve(sf) {
                    let (bs, mut tr) = (rp.start(rp.depth), st.tr());
                    if sf > bs {
                        let bp = sf.saturating_sub(1);
                        if tr.delete(bp, ct).is_ok() {
                            let _ = tr.split(bp, 1, None);
                            let _ = self.session.dispatch(tr);
                        }
                    } else if tr.delete(sf, ct).is_ok() {
                        let _ = self.session.dispatch(tr);
                    }
                }
            } else {
                let st = self.session.state();
                let from = st.selection().resolved_from();
                if from.parent().is_textblock() && from.parent().text_content().trim() == "/" {
                    let mut tr = st.tr();
                    if tr.delete(from.start(from.depth), from.end(from.depth)).is_ok() {
                        let _ = self.session.dispatch(tr);
                    }
                }
            }
            match kind {
                ComposerBlockKind::CodeFence if !self.session.is_active(Some("codeBlock"), None) => { self.run_named("setCodeBlock", json!({})); }
                ComposerBlockKind::Quote if !self.session.is_active(Some("blockquote"), None) => { self.run_named("toggleBlockquote", json!({})); }
                ComposerBlockKind::Heading => { self.run_named("setHeading", json!({ "level": 3 })); }
                ComposerBlockKind::BulletList if !self.session.is_active(Some("bulletList"), None) => { self.run_named("toggleBulletList", json!({})); }
                ComposerBlockKind::NumberedList if !self.session.is_active(Some("orderedList"), None) => { self.run_named("toggleOrderedList", json!({})); }
                ComposerBlockKind::Table => {
                    self.run_named("insertTable", json!({ "rows": 3, "cols": 3, "withHeaderRow": true }));
                }
                ComposerBlockKind::Callout => {
                    if !self.session.is_active(Some("blockquote"), None) {
                        self.run_named("toggleBlockquote", json!({}));
                    }
                    let mut tr = self.session.state().tr();
                    tr.insert_text("[!NOTE] ", None, None);
                    tr.scroll_into_view();
                    let _ = self.session.dispatch(tr);
                }
                ComposerBlockKind::Details => {
                    self.run_named("setCodeBlock", json!({ "language": "spoiler" }));
                }
                ComposerBlockKind::MathBlock => {
                    self.run_named("setCodeBlock", json!({ "language": "math" }));
                }
                ComposerBlockKind::Meet
                | ComposerBlockKind::Status
                | ComposerBlockKind::Dnd
                | ComposerBlockKind::Me
                | ComposerBlockKind::Remind
                | ComposerBlockKind::Note
                | ComposerBlockKind::Issue => {
                    let prefix = match kind {
                        ComposerBlockKind::Meet => "/meet ",
                        ComposerBlockKind::Status => "/status ",
                        ComposerBlockKind::Dnd => "/dnd 30m",
                        ComposerBlockKind::Me => "/me ",
                        ComposerBlockKind::Remind => "/remind 10m ",
                        ComposerBlockKind::Note => "/note ",
                        ComposerBlockKind::Issue => "/issue ",
                        _ => "",
                    };
                    let mut tr = self.session.state().tr();
                    tr.insert_text(prefix, None, None);
                    tr.scroll_into_view();
                    let _ = self.session.dispatch(tr);
                }
                _ => {}
            }
            self.session.focus();
            self.sync_to_store(store);
        };
        pub fn insert_text_at_caret(&self, text: &str, store: ClientStore) => {
            let mut tr = self.session.state().tr();
            tr.insert_text(text, None, None);
            tr.scroll_into_view();
            let _ = self.session.dispatch(tr);
            self.session.focus();
            self.sync_to_store(store);
        };
        pub fn replace_slash_query_with_text(&self, text: &str, store: ClientStore) => {
            let st = self.session.state();
            let mut tr = st.tr();
            if let Some((sf, ct, _)) = self.active_slash_query_at_caret() {
                if tr.delete(sf, ct).is_ok() {
                    tr.insert_text(text, Some(sf), Some(sf));
                } else {
                    tr.insert_text(text, None, None);
                }
            } else {
                let from = st.selection().resolved_from();
                if from.parent().is_textblock() && from.parent().text_content().trim() == "/" {
                    let start = from.start(from.depth);
                    let end = from.end(from.depth);
                    if tr.delete(start, end).is_ok() {
                        tr.insert_text(text, Some(start), Some(start));
                    } else {
                        tr.insert_text(text, None, None);
                    }
                } else {
                    tr.insert_text(text, None, None);
                }
            }
            tr.scroll_into_view();
            let _ = self.session.dispatch(tr);
            self.session.focus();
            self.sync_to_store(store);
        };
        pub fn insert_link_at_caret(&self, label: &str, url: &str, store: ClientStore) => {
            let disp = if label.trim().is_empty() { url.trim() } else { label.trim() };
            if disp.is_empty() || url.trim().is_empty() { return; }
            let Some(lty) = self.schema.mark_type("link") else { return; };
            let mut attrs = Attrs::new();
            attrs.insert("href".to_string(), Value::from(url.trim()));
            let Ok(lm) = lty.create(Some(attrs)) else { return; };
            let st = self.session.state();
            let (sel, mut tr) = (st.selection(), st.tr());
            let (from, to) = (sel.from(), sel.to());
            let ex: Vec<_> = sel.resolved_from().marks().into_iter().filter(|m| m.ty.name() != "link").collect();
            let mut with_link = ex.clone();
            with_link.push(lm);
            if tr.replace_with(from, to, Fragment::from(vec![self.schema.text(disp, with_link)])).is_ok() {
                let next_sel = TextSelection::create(tr.doc(), from + disp.encode_utf16().count(), None);
                tr.set_selection(next_sel);
                tr.set_stored_marks(Some(ex));
                tr.scroll_into_view();
                let _ = self.session.dispatch(tr);
                self.session.focus();
                self.sync_to_store(store);
            }
        };
        pub fn insert_mention_trigger(&self, store: ClientStore) => {
            let st = self.session.state();
            if is_in_node_type(&st, "codeBlock") {
                let rp = st.selection().resolved_from();
                if let Some(d) = (1..=rp.depth).rev().find(|&d| rp.node(d).ty().name() == "codeBlock")
                    && let Some(pty) = self.schema.node_type("paragraph")
                    && let Ok(para) = pty.create(None, Fragment::from(vec![self.schema.text("@", Vec::new())]), Vec::new())
                {
                    let (after_cb, mut tr) = (rp.after(d), st.tr());
                    if tr.insert(after_cb, Fragment::from(vec![para])).is_ok() {
                        let sel = TextSelection::create(tr.doc(), after_cb + 2, None);
                        tr.set_selection(sel);
                        tr.scroll_into_view();
                        let _ = self.session.dispatch(tr);
                        self.session.focus();
                        self.sync_to_store(store);
                        return;
                    }
                }
            }
            let sel = st.selection();
            let (from, to) = (sel.from(), sel.to());
            let Ok(rp) = st.doc().resolve(from) else { return; };
            if !rp.parent().is_textblock() { return; }
            let before = st.doc().text_between(rp.start(rp.depth), from, Some("\n"), Some("\u{FFFC}"));
            if from == to && let Some((at_i, q)) = active_mention_query(&before) && q.is_empty() && at_i + 1 == before.len() {
                let mut tr = st.tr();
                if tr.delete(from.saturating_sub(1), from).is_ok() {
                    tr.scroll_into_view();
                    let _ = self.session.dispatch(tr);
                    self.session.focus();
                    self.sync_to_store(store);
                }
                return;
            }
            let sp = before.chars().next_back().is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}' | '\u{FFFC}'));
            self.insert_text_at_caret(if sp { " @" } else { "@" }, store);
        };
        fn apply_mention_inner(
            &self,
            label: &str,
            member: Option<(Uuid, String)>,
            store: ClientStore,
            persist: bool,
            focus: bool,
        ) -> Option<String> => {
            let prev_md = self.to_markdown();
            if !self.insert_mention_into_session(label) {
                return None;
            }
            if focus {
                self.session.focus();
            }
            let md = self.sync_to_store(store);
            if let Some((user_id, display_name)) = member {
                record_inserted_draft_mention_in_store(store, &prev_md, &md, user_id, &display_name);
                if persist {
                    persist_composer_draft_after_mention(store, &md);
                }
            }
            Some(md)
        };
        pub fn apply_mention(&self, label: &str, member: Option<(Uuid, String)>, store: ClientStore) => {
            let _ = self.apply_mention_inner(label, member, store, true, true);
        };
        pub fn insert_member_mention(&self, user_id: Uuid, display_name: &str, focus: bool, store: ClientStore) => {
            let prev_md = self.to_markdown();
            let clean_name = crate::composer::sanitize_wysiwyg_mention_label(display_name);
            let ins_token = format!("@{clean_name}");
            let st = self.session.state();
            if is_in_node_type(&st, "codeBlock") {
                let rp = st.selection().resolved_from();
                if let Some(d) = (1..=rp.depth).rev().find(|&d| rp.node(d).ty().name() == "codeBlock")
                    && let Some(pty) = self.schema.node_type("paragraph")
                    && let Ok(para) = pty.create(None, Fragment::from(vec![self.schema.text(&format!("{ins_token} "), Vec::new())]), Vec::new())
                {
                    let (after_cb, mut tr) = (rp.after(d), st.tr());
                    if tr.insert(after_cb, Fragment::from(vec![para])).is_ok() {
                        let sel = TextSelection::create(tr.doc(), after_cb + 1 + format!("{ins_token} ").encode_utf16().count(), None);
                        tr.set_selection(sel);
                        tr.scroll_into_view();
                        let _ = self.session.dispatch(tr);
                        if focus { self.session.focus(); }
                        let md = self.sync_to_store(store);
                        record_inserted_draft_mention(store, &prev_md, &md, user_id, display_name);
                        return;
                    }
                }
            }
            let sel = st.selection();
            let (from, to) = (sel.from(), sel.to());
            let Ok(rp) = st.doc().resolve(from) else { return; };
            if !rp.parent().is_textblock() { return; }
            let before = st.doc().text_between(rp.start(rp.depth), from, Some("\n"), Some("\u{FFFC}"));
            let mut rep_from = from;
            let mut before_eff = before.as_str();
            if before_eff.ends_with('@') {
                let stripped = &before_eff[..before_eff.len() - 1];
                let valid_boundary = stripped
                    .chars()
                    .next_back()
                    .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | ',' | '\u{FF0C}' | '\u{FFFC}'));
                if valid_boundary {
                    rep_from = from.saturating_sub(1);
                    before_eff = stripped;
                }
            }
            let needs_space = before_eff
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}' | '\u{FFFC}'));
            let text_to_insert = if needs_space {
                format!(" {ins_token} ")
            } else {
                format!("{ins_token} ")
            };
            let mut tr = st.tr();
            tr.insert_text(&text_to_insert, Some(rep_from), Some(to));
            tr.scroll_into_view();
            let _ = self.session.dispatch(tr);
            if focus { self.session.focus(); }
            let md = self.sync_to_store(store);
            record_inserted_draft_mention(store, &prev_md, &md, user_id, display_name);
        };
        pub fn apply_editor_action(&self, action: ComposerEditorAction, store: ClientStore) => match action {
            ComposerEditorAction::Focus => self.session.focus(),
            ComposerEditorAction::InsertText(t) => self.insert_text_at_caret(&t, store),
            ComposerEditorAction::InsertLink { label, url } => self.insert_link_at_caret(&label, &url, store),
            ComposerEditorAction::ToggleMode(m) => self.apply_mode(m, store),
            ComposerEditorAction::InsertBlock(k) => self.apply_block(k, store),
            ComposerEditorAction::InsertMentionTrigger => self.insert_mention_trigger(store),
            ComposerEditorAction::ApplyMention { label, member } => self.apply_mention(&label, member, store),
            ComposerEditorAction::ApplyMentions(items) => {
                if items.is_empty() {
                    return;
                }
                let mut last_md = None;
                let mut has_member = false;
                for (label, member) in items {
                    has_member |= member.is_some();
                    if let Some(md) = self.apply_mention_inner(&label, member, store, false, false) {
                        last_md = Some(md);
                    }
                }
                if let Some(md) = last_md {
                    self.session.focus();
                    if has_member {
                        persist_composer_draft_after_mention(store, &md);
                    }
                }
            }
            ComposerEditorAction::InsertMemberMention { user_id, display_name, focus } => self.insert_member_mention(user_id, &display_name, focus, store),
        };
    }
    fns {
        fn record_inserted_draft_mention_in_store(
            store: ClientStore,
            prev_md: &str,
            md: &str,
            user_id: Uuid,
            display_name: &str,
        ) => {
            let candidates = crate::composer::mention_token_variants(display_name);
            let prev_u16: Vec<u16> = prev_md.encode_utf16().collect();
            let next_u16: Vec<u16> = md.encode_utf16().collect();
            let pref_u16 = prev_u16
                .iter()
                .zip(next_u16.iter())
                .take_while(|(a, b)| a == b)
                .count();
            store.composer_mentions.update(|ms| {
                let chosen = candidates
                    .iter()
                    .flat_map(|ins| {
                        md.match_indices(ins.as_str()).map(move |(b_pos, _)| {
                            md[..b_pos].encode_utf16().count()
                        })
                    })
                    .filter_map(|u16_pos| {
                        let len_u16 =
                            crate::composer::matched_mention_len_u16_at(md, u16_pos, display_name)?;
                        let end_u16 = u16_pos + len_u16;
                        (!ms.iter().any(|m| {
                            let cs = m.start.0 as usize;
                            let ce = cs.saturating_add(m.length.0 as usize);
                            u16_pos < ce && end_u16 > cs
                        }))
                        .then_some((u16_pos, len_u16))
                    })
                    .min_by_key(|&(u16_pos, _)| u16_pos.abs_diff(pref_u16));
                if let Some((start_u16, len_u16)) = chosen {
                    ms.push(DraftMention {
                        user_id,
                        display_name: display_name.to_string(),
                        start: Utf16Offset(start_u16 as u32),
                        length: Utf16Offset(len_u16 as u32),
                    });
                    ms.sort_by_key(|m| m.start.0);
                }
            });
        };
        fn persist_composer_draft_after_mention(store: ClientStore, md: &str) => {
            let ch_id = store.active_channel_id.get_untracked();
            if !ch_id.is_nil() && store.editing_message_id.get_untracked().is_none() {
                store.known_nonempty_draft_channels.with(|s| {
                    s.insert(ch_id);
                });
                store.sync_channel_draft_preview(ch_id, md, chrono::Utc::now());
                let mentions = store.composer_mentions.get_untracked();
                if !store.local_demo_active.get_untracked() {
                    crate::local_cache::persist_local_draft(ch_id, md.to_string(), mentions.clone());
                }
                if store.is_live_connected_untracked() {
                    crate::live_api_ext::save_live_draft(store, ch_id, md.to_string(), mentions);
                }
            }
        };
        fn record_inserted_draft_mention(
            store: ClientStore,
            prev_md: &str,
            md: &str,
            user_id: Uuid,
            display_name: &str,
        ) => {
            record_inserted_draft_mention_in_store(store, prev_md, md, user_id, display_name);
            persist_composer_draft_after_mention(store, md);
        };
        fn register_thread_mention_inserter(id: u64, draft: Signal<String>, h: ThreadMentionInserter) => {
            THREAD_MENTION_INSERTERS.with(|list| {
                list.borrow_mut().push((id, draft, h));
            });
        };
        fn unregister_thread_mention_inserter(id: u64) => {
            THREAD_MENTION_INSERTERS.with(|list| {
                list.borrow_mut().retain(|(eid, _, _)| *eid != id);
            });
        };
        pub(crate) fn try_apply_thread_mentions_at_caret(
            draft: Signal<String>,
            choices: &[MentionChoice],
        ) -> bool => {
            let handler = THREAD_MENTION_INSERTERS.with(|list| {
                list.borrow()
                    .iter()
                    .rev()
                    .find(|(_, d, _)| *d == draft)
                    .map(|(_, _, h)| h.clone())
            });
            if let Some(h) = handler {
                h(choices);
                true
            } else {
                false
            }
        };
        fn register_event_handler(id: u64, h: PluginEventHandler) => {
            COMPOSER_EVENT_HANDLERS.with(|m| { m.borrow_mut().insert(id, h); });
        };
        fn unregister_event_handler(id: u64) => {
            COMPOSER_EVENT_HANDLERS.with(|m| { m.borrow_mut().remove(&id); });
        };
        fn emit_plugin_event(id: u64, ev: ComposerPluginEvent) -> bool => {
            COMPOSER_EVENT_HANDLERS.with(|m| m.borrow().get(&id).cloned()).is_some_and(|cb| { cb(ev); true })
        };
        fn mention_mark_extension() -> Extension => Extension::mark("mention", |_| {
            let mut ka = AttrSpec::default();
            ka.default = Some(Value::from("member"));
            let mut spec = MarkSpec::default();
            spec.attrs = vec![("kind".to_string(), ka)];
            spec.inclusive = false;
            spec.spanning = false;
            spec.excludes = Some("mention".to_string());
            spec
        });
        fn is_in_node_type(state: &EditorState, type_name: &str) -> bool => {
            let from = state.selection().resolved_from();
            (1..=from.depth).rev().any(|d| from.node(d).ty().name() == type_name)
        };
        fn compute_caret_snap(st: &EditorState) -> ComposerCaretSnap => {
            let sel = st.selection();
            let from_rp = sel.resolved_from();
            let mut in_code_block = false;
            let mut in_table = false;
            for d in (1..=from_rp.depth).rev() {
                match from_rp.node(d).ty().name() {
                    "codeBlock" => in_code_block = true,
                    "table" => in_table = true,
                    _ => {}
                }
            }
            let show_bubble = !sel.empty()
                && !in_code_block
                && !st.doc().text_between(sel.from(), sel.to(), Some("\n"), None).trim().is_empty();
            let (mut slash_query, mut mention_query) = (None, None);
            if sel.empty() && !in_code_block {
                let head = sel.head();
                if let Ok(rp) = st.doc().resolve(head) {
                    let parent = rp.parent();
                    if parent.is_textblock() && !parent.ty().spec().code {
                        // Zero-allocation fast path: skip `doc.text_between` completely when the
                        // active textblock contains neither `/` nor `@`.
                        let mut has_slash = false;
                        let mut has_at = false;
                        for i in 0..parent.child_count() {
                            if let Some(t) = parent.child(i).text() {
                                if !has_slash && t.contains('/') { has_slash = true; }
                                if !has_at && t.contains('@') { has_at = true; }
                                if has_slash && has_at { break; }
                            }
                        }
                        if has_slash || has_at {
                            let bs = rp.start(rp.depth);
                            let before = st.doc().text_between(bs, head, Some("\n"), Some("\u{FFFC}"));
                            if has_slash {
                                let lsb = before.rfind('\u{FFFC}').map_or(0, |i| i + '\u{FFFC}'.len_utf8());
                                if let Some(q) = before[lsb..].strip_prefix('/')
                                    && !q.contains('/')
                                    && !q.chars().any(char::is_whitespace)
                                    && q.chars().count() <= 24
                                {
                                    slash_query = Some((
                                        bs + before[..lsb].encode_utf16().count(),
                                        head,
                                        q.to_lowercase(),
                                    ));
                                }
                            }
                            if has_at && let Some((at_b, q)) = active_mention_query(&before) {
                                mention_query = Some((bs + before[..at_b].encode_utf16().count(), q));
                            }
                        }
                    }
                }
            }
            ComposerCaretSnap {
                in_code_block,
                in_table,
                show_bubble,
                slash_query,
                mention_query,
            }
        };
        fn is_mention_stop(c: char) -> bool => {
            c.is_whitespace() || matches!(c, ',' | '.' | ':' | ';' | '!' | '?' | ')' | ']' | '\u{FF0C}' | '\u{3002}' | '\u{3001}' | '\u{FFFC}')
        };
        fn find_mention_spans(text: &str, idx: &crate::state::MentionNameIndex) -> Vec<(usize, usize, &'static str)> => {
            let mut out = Vec::new();
            if !text.contains('@') { return out; }
            let (zh_all, en_all, me) = (oarchat_i18n::t(Locale::ZhCn, "mentionAllLabel"), oarchat_i18n::t(Locale::En, "mentionAllLabel"), idx.current_user_name.as_str());
            let (mut sf, mut u16_b, mut u16_p) = (0usize, 0usize, 0usize);
            while let Some(rel) = text[sf..].find('@') {
                let at_b = sf + rel;
                if at_b > 0 {
                    let prev = text[..at_b].chars().next_back().unwrap_or(' ');
                    if !prev.is_whitespace() && !matches!(prev, '(' | '[' | ',' | '\u{FF0C}' | '\u{3001}' | '\u{FFFC}') {
                        sf = at_b + 1;
                        continue;
                    }
                }
                let after = &text[at_b + 1..];
                if after.is_empty() { break; }
                let mut matched = idx.match_prefix(after).and_then(|(name, _)| {
                    let rest = &after[name.len()..];
                    (rest.is_empty() || rest.chars().next().is_some_and(is_mention_stop)).then(|| {
                        let k = if !me.is_empty() && name.eq_ignore_ascii_case(me) { "broadcast" } else { "member" };
                        (at_b + 1 + name.len(), k)
                    })
                });
                if matched.is_none() {
                    let tlen: usize = after.chars().take_while(|&c| !is_mention_stop(c)).map(char::len_utf8).sum();
                    if tlen > 0 {
                        let tok = &after[..tlen];
                        let bc = ["all", "everyone", "channel", en_all].iter().any(|a| tok.eq_ignore_ascii_case(a))
                            || tok == zh_all || (!me.is_empty() && tok.eq_ignore_ascii_case(me));
                        if bc { matched = Some((at_b + 1 + tlen, "broadcast")); }
                    }
                }
                if let Some((eb, kind)) = matched {
                    u16_p += text[u16_b..at_b].encode_utf16().count();
                    let s16 = u16_p;
                    u16_p += text[at_b..eb].encode_utf16().count();
                    u16_b = eb;
                    if u16_p > s16 { out.push((s16, u16_p, kind)); }
                    sf = eb;
                } else {
                    sf = at_b + 1;
                }
            }
            out
        };
        fn sync_mention_marks_transaction(state: &EditorState, bridge: &ComposerPluginBridge) -> Option<Transaction> => {
            let mty = state.schema().mark_type("mention")?;
            let mut needs = false;
            state.doc().descendants(&mut |n, _, _, _| {
                if needs || n.ty().spec().code { return false; }
                if n.is_textblock() {
                    needs = (0..n.child_count()).any(|i| {
                        let c = n.child(i);
                        c.marks().iter().any(|m| m.ty.name() == "mention") || c.text().is_some_and(|t| t.contains('@'))
                    });
                    return false;
                }
                true
            });
            if !needs { return None; }
            let idx = bridge.mention_index.lock().map(|g| Arc::clone(&g)).unwrap_or_default();
            let (mut desired, mut existing) = (Vec::new(), Vec::<(usize, usize, String)>::new());
            state.doc().descendants(&mut |n, pos, _, _| {
                if n.ty().spec().code { return false; }
                if n.is_textblock() {
                    let (cs, mut off, mut has_at) = (pos + 1, 0usize, false);
                    for i in 0..n.child_count() {
                        let (c, sz) = (n.child(i), n.child(i).node_size());
                        has_at |= c.text().is_some_and(|t| t.contains('@'));
                        if let Some(m) = c.marks().iter().find(|m| m.ty.name() == "mention") {
                            let k = m.attrs.get("kind").and_then(Value::as_str).unwrap_or("member").to_string();
                            let (f, t) = (cs + off, cs + off + sz);
                            if let Some(last) = existing.last_mut() && last.1 == f && last.2 == k { last.1 = t; }
                            else { existing.push((f, t, k)); }
                        }
                        off += sz;
                    }
                    if has_at {
                        let mut bt = String::new();
                        for i in 0..n.child_count() {
                            let c = n.child(i);
                            if let Some(t) = c.text() { bt.push_str(t); } else if c.is_leaf() { bt.push('\u{FFFC}'); }
                        }
                        for (s, e, k) in find_mention_spans(&bt, &idx) { desired.push((cs + s, cs + e, k)); }
                    }
                    return false;
                }
                true
            });
            if desired.len() == existing.len() && desired.iter().zip(&existing).all(|((df, dt, dk), (ef, et, ek))| df == ef && dt == et && *dk == ek.as_str()) {
                return None;
            }
            let (mut tr, dsz) = (state.tr(), state.doc().content().size());
            if !existing.is_empty() && dsz > 0 { let _ = tr.remove_mark(0, dsz, MarkMatch::Type(mty.clone())); }
            for (f, t, k) in desired {
                let mut a = Attrs::new();
                a.insert("kind".to_string(), Value::from(k));
                if let Ok(m) = mty.create(Some(a)) { let _ = tr.add_mark(f, t, m); }
            }
            tr.set_meta(ADD_TO_HISTORY, Value::Bool(false));
            tr.set_meta(MENTION_SYNC_META, Value::Bool(true));
            Some(tr)
        };
        fn try_task_list_upgrade(state: &EditorState, from: usize, to: usize, text: &str, dispatch: &mut dyn FnMut(Transaction)) -> bool => {
            if text != " " || from != to || !is_in_node_type(state, "listItem") { return false; }
            let Ok(rp) = state.doc().resolve(from) else { return false; };
            if !rp.parent().is_textblock() || rp.parent().ty().spec().code { return false; }
            let checked = match state.doc().text_between(rp.start(rp.depth), from, Some("\n"), Some("\u{FFFC}")).as_str() {
                "[]" | "[ ]" => false,
                "[x]" | "[X]" => true,
                _ => return false,
            };
            let (Some(tl_ty), Some(ti_ty)) = (state.schema().node_type("taskList"), state.schema().node_type("taskItem")) else { return false; };
            let (mut li_d, mut bl_d) = (None, None);
            for d in (1..=rp.depth).rev() {
                let nm = rp.node(d).ty().name();
                if li_d.is_none() && nm == "listItem" { li_d = Some(d); }
                else if li_d.is_some() && nm == "bulletList" { bl_d = Some(d); break; }
            }
            let Some(bl_d) = bl_d.filter(|&d| rp.node(d).child_count() == 1) else { return false; };
            let Ok(para) = rp.parent().ty().create(None, Fragment::empty(), Vec::new()) else { return false; };
            let mut ia = Attrs::new();
            ia.insert("checked".to_string(), Value::Bool(checked));
            let Ok(ti) = ti_ty.create(Some(ia), Fragment::from(vec![para]), Vec::new()) else { return false; };
            let Ok(tl) = tl_ty.create(None, Fragment::from(vec![ti]), Vec::new()) else { return false; };
            let (bb, ba, mut tr) = (rp.before(bl_d), rp.after(bl_d), state.tr());
            if tr.replace_with(bb, ba, Fragment::from(vec![tl])).is_ok() {
                let sel = TextSelection::create(tr.doc(), bb + 3, None);
                tr.set_selection(sel);
                tr.scroll_into_view();
                dispatch(tr);
                return true;
            }
            false
        };
        fn try_bold_italic_rule(state: &EditorState, from: usize, to: usize, text: &str, dispatch: &mut dyn FnMut(Transaction)) -> bool => {
            if text != "*" || from != to { return false; }
            let Ok(rp) = state.doc().resolve(from) else { return false; };
            if !rp.parent().is_textblock() || rp.parent().ty().spec().code { return false; }
            let (Some(bty), Some(ity)) = (state.schema().mark_type("bold"), state.schema().mark_type("italic")) else { return false; };
            let bs = rp.start(rp.depth);
            let comb = format!("{}*", state.doc().text_between(bs, from, Some("\n"), Some("\u{FFFC}")));
            let Some(open_i) = comb.strip_suffix("***").and_then(|s| s.rfind("***")) else { return false; };
            let inner = &comb[open_i + 3..comb.len() - 3];
            if inner.is_empty() || inner.starts_with(char::is_whitespace) || inner.ends_with(char::is_whitespace) || inner.contains('*') {
                return false;
            }
            let (Ok(bm), Ok(im)) = (bty.create(None), ity.create(None)) else { return false; };
            let (ms16, mut tr) = (bs + comb[..open_i].encode_utf16().count(), state.tr());
            if tr.replace_with(ms16, to, Fragment::from(vec![state.schema().text(inner, vec![bm, im])])).is_ok() {
                let sel = TextSelection::create(tr.doc(), ms16 + inner.encode_utf16().count(), None);
                tr.set_selection(sel);
                tr.set_stored_marks(Some(Vec::new()));
                tr.scroll_into_view();
                dispatch(tr);
                return true;
            }
            false
        };
        fn handle_plugin_key(id: u64, br: &ComposerPluginBridge, state: &EditorState, ev: &RichKeyEvent) -> bool => {
            use ComposerPluginEvent as E;
            if br.slash_menu_open.load(Ordering::Relaxed) {
                let act = match ev.key.as_str() {
                    "ArrowDown" => Some(E::SlashMove(1)), "ArrowUp" => Some(E::SlashMove(-1)),
                    "Escape" => Some(E::SlashClose), "Enter" | "Return" | "Tab" => Some(E::SlashConfirm), _ => None,
                };
                if let Some(a) = act { return emit_plugin_event(id, a); }
            }
            if br.mention_menu_open.load(Ordering::Relaxed) {
                let act = match ev.key.as_str() {
                    "ArrowDown" => Some(E::MentionMove(1)), "ArrowUp" => Some(E::MentionMove(-1)),
                    "Escape" => Some(E::MentionDismiss), "Enter" | "Return" | "Tab" => Some(E::MentionConfirm), _ => None,
                };
                if let Some(a) = act { return emit_plugin_event(id, a); }
            }
            let (cmd, kl, in_cb) = (ev.mod_key || ev.ctrl || ev.meta, ev.key.to_ascii_lowercase(), is_in_node_type(state, "codeBlock"));
            if cmd && (ev.shift ^ ev.alt) && kl == "p" { return emit_plugin_event(id, E::TogglePreview); }
            // Match toolbar Code hint (`⌘E` on macOS, `Ctrl+E` on Windows/Linux) while preserving
            // native macOS `Ctrl+E` move-to-end-of-line navigation (`ev.mod_key` is false for Ctrl on macOS).
            // Works both outside and inside codeBlock so `⌘E` / `Ctrl+E` toggles out of fenced code blocks too.
            if ev.mod_key && !ev.shift && !ev.alt && kl == "e" {
                return emit_plugin_event(id, E::ToggleMode(MarkdownMode::Code));
            }
            if !in_cb {
                if cmd && ev.shift && !ev.alt && kl == "u" {
                    return emit_plugin_event(id, E::OpenInsertLink);
                }
                if cmd && ev.alt && !ev.shift && kl == "k" {
                    return emit_plugin_event(id, E::OpenInsertLink);
                } else if !cmd && ev.shift && ev.alt {
                    let m = match kl.as_str() {
                        "x" => Some(MarkdownMode::Strike), "9" | "(" => Some(MarkdownMode::Quote),
                        "8" | "*" => Some(MarkdownMode::Ul), "7" | "&" => Some(MarkdownMode::Ol), _ => None,
                    };
                    if let Some(mode) = m { return emit_plugin_event(id, E::ToggleMode(mode)); }
                }
            }
            let is_single_empty_paragraph = state.doc().child_count() == 1
                && state.doc().child(0).ty().name() == "paragraph"
                && state.doc().text_content().is_empty();
            if ev.key == "ArrowUp"
                && !cmd
                && !ev.shift
                && !ev.alt
                && !br.is_compact.load(Ordering::Relaxed)
                && !br.emoji_open.load(Ordering::Relaxed)
                && !br.has_edit_or_quote.load(Ordering::Relaxed)
                && br.allow_quick_edit_up.load(Ordering::Relaxed)
                && is_single_empty_paragraph
            {
                return emit_plugin_event(id, E::EditLastMessage);
            }
            if ev.key == "Escape" && (br.emoji_open.load(Ordering::Relaxed) || br.has_edit_or_quote.load(Ordering::Relaxed)) {
                return emit_plugin_event(id, E::EscapeDismiss);
            }
            if ev.key == "Enter" || ev.key == "Return" {
                if br.is_compact.load(Ordering::Relaxed) { return false; }
                if cmd && !ev.shift { return emit_plugin_event(id, E::SendMessage); }
                if ev.shift || in_cb || ["listItem", "taskItem", "tableCell", "tableHeader"].iter().any(|t| is_in_node_type(state, t)) {
                    return false;
                }
                if br.enter_to_send.load(Ordering::Relaxed) { return emit_plugin_event(id, E::SendMessage); }
            }
            false
        };
        fn serialize_doc_to_markdown(doc: &Node) -> String => {
            let raw = MarkdownFormat::default()
                .serialize(doc)
                .unwrap_or_else(|_| crate::composer::escape_markdown_plain_text(&doc.text_content()));
            let trimmed = raw.strip_suffix('\n').unwrap_or(&raw);
            oarchat_markdown::unescape_wysiwyg_extensions(trimmed)
        };
        pub fn build_composer_rich_styles(bs: f32, lh: f32, compact: bool) -> RichEditorStyles => {
            let sr = StyleRefinement::default;
            let ps = |r: StyleRefinement| Some(PartStyle(Style::from(r)));
            let blk_bg = [P::subtle(), P::surface()][compact as usize];
            let tbl_sz = px((bs - 1.0).max(12.5));
            let nodes: BTreeMap<String, Style> = [
                ("paragraph", sr().text_size(px(bs)).line_height(px(lh)).text_color(P::ink()).py(px(1.0))),
                ("heading", sr().font_weight(FontWeight::BOLD).text_color(P::ink()).pt(px(8.0)).pb(px(2.0))),
                ("heading[level=1]", sr().text_size(px(bs + 5.0)).line_height(px(((bs + 5.0) * 1.26).round())).pt(px(12.0)).pb(px(3.0))),
                ("heading[level=2]", sr().text_size(px(bs + 3.0)).line_height(px(((bs + 3.0) * 1.30).round())).pt(px(10.0)).pb(px(3.0))),
                ("heading[level=3]", sr().text_size(px(bs + 1.0)).line_height(px(((bs + 1.0) * 1.34).round())).pt(px(8.0)).pb(px(2.0))),
                ("blockquote", sr().pl(px(12.0)).pr(px(10.0)).py(px(4.0)).my(px(3.0)).border_l(px(3.0)).border_color(P::accent()).bg(blk_bg).rounded(px(5.0)).text_color(P::ink2()).italic()),
                ("codeBlock", sr().px(px(12.0)).py(px(8.0)).my(px(4.0)).rounded(px(R::SM)).bg(blk_bg).border_1().border_color(P::line()).font_family(TideFontFamilies::MONO).text_size(px((bs - 1.5).max(12.0))).line_height(px((lh - 2.0).max(18.5))).text_color(P::ink())),
                ("bulletList", sr().pl(px(18.0)).py(px(1.0))),
                ("orderedList", sr().pl(px(20.0)).py(px(1.0))),
                ("taskList", sr().pl(px(2.0)).py(px(1.0))),
                ("horizontalRule", sr().my(px(6.0)).h(px(1.0)).bg(P::line_strong())),
                ("table", sr().my(px(4.0)).rounded(px(6.0)).border_1().border_color(P::line())),
                ("tableHeader", sr().px(px(8.0)).py(px(5.0)).bg(P::subtle()).border_1().border_color(P::line()).font_weight(FontWeight::SEMIBOLD).text_size(tbl_sz)),
                ("tableCell", sr().px(px(8.0)).py(px(5.0)).border_1().border_color(P::line()).text_size(tbl_sz)),
            ].into_iter().map(|(k, v)| (k.to_string(), Style::from(v))).collect();
            let marks: BTreeMap<String, Style> = [
                ("bold", sr().font_weight(FontWeight::BOLD)),
                ("italic", sr().italic()),
                ("strike", sr().line_through()),
                ("code", sr().font_family(TideFontFamilies::MONO).text_size(px(T::inline_code_size(bs))).text_color(P::accent()).bg(blk_bg).rounded(px(4.0))),
                ("link", sr().text_color(P::accent()).underline()),
                ("mention", sr().font_weight(FontWeight::MEDIUM).text_color(P::accent()).bg(P::accent_soft()).rounded(px(4.0))),
                ("mention[kind=broadcast]", sr().font_weight(FontWeight::SEMIBOLD).text_color(P::amber_text()).bg(P::amber_soft()).rounded(px(4.0))),
            ].into_iter().map(|(k, v)| (k.to_string(), Style::from(v))).collect();
            let mut st = RichEditorStyles::default();
            (st.root, st.content) = (ps(sr().w_full().bg(P::transparent())), ps(sr().p_0().text_size(px(bs)).line_height(px(lh)).text_color(P::ink())));
            (st.caret, st.selection, st.composition) = (ps(sr().bg(P::accent())), ps(sr().bg(P::accent_soft())), ps(sr().text_color(P::ink()).underline()));
            st.placeholder = ps(sr().text_color(P::ink4()).text_size(px(bs)).line_height(px(lh)));
            (st.bullet_marker, st.ordered_marker) = (ps(sr().text_color(P::ink3()).font_weight(FontWeight::SEMIBOLD)), ps(sr().text_color(P::ink3()).font_weight(FontWeight::MEDIUM)));
            st.task_checkbox = ps(sr().w(px(15.0)).h(px(15.0)).rounded(px(4.0)).border_1().border_color(P::line_strong()).bg(P::surface()).checked(|s| s.bg(P::accent()).border_color(P::accent())));
            (st.task_checkmark, st.nodes, st.marks) = (ps(sr().text_color(P::on_brand())), Some(PartStyles(nodes)), Some(PartStyles(marks)));
            st
        };
        fn composer_bubble_menu(store: ClientStore, handle: ComposerRichHandle) -> View => {
            const MODES: [(MarkdownMode, I); 5] = [
                (MarkdownMode::Bold, I::Bold), (MarkdownMode::Italic, I::Italic),
                (MarkdownMode::Strike, I::Strikethrough), (MarkdownMode::Code, I::Code), (MarkdownMode::Link, I::Link),
            ];
            let is_mac = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
            let mut bar = ui_row(2.0).test_id("composer-bubble-menu").px(px(5.0)).py(px(4.0)).rounded(px(9.0))
                .bg(P::menu_surface()).border_1().border_color(P::menu_border()).shadow_lg();
            for (idx, (mode, icon)) in MODES.into_iter().enumerate() {
                if idx == 3 { bar = bar.child(view().px(px(2.0)).child(view().w(px(1.0)).h(px(14.0)).bg(P::line_strong()))); }
                let (h1, h2, h3, h4) = (handle.clone(), handle.clone(), handle.clone(), handle.clone());
                let tip = move || {
                    let base = store.tr(mode.i18n_label_key());
                    SharedString::from(mode.shortcut_hint(is_mac).map_or(base.clone(), |h| format!("{base} ({h})")))
                };
                let btn = ui_pressable(&format!("bubble-fmt-{}", mode.id()), move || h4.apply_mode(mode, store))
                    .w(px(26.0)).h(px(26.0)).rounded(px(6.0))
                    .bg(move || [P::transparent(), P::accent_soft()][h1.is_mode_active(mode) as usize])
                    .hover(move |s| s.bg(move || [P::subtle(), P::accent_soft()][h2.is_mode_active(mode) as usize]))
                    .tooltip(oarchat_tooltip(tip)).items_center().justify_center()
                    .child(tide_icon(icon, 13.5, move || [P::ink2(), P::accent()][h3.is_mode_active(mode) as usize]));
                bar = bar.child(btn);
            }
            bar
        };
        pub fn bind_composer_rich_lifecycle(
            store: ClientStore, handle: ComposerRichHandle, slash_menu_open: Signal<bool>,
            mention_menu_open: Signal<bool>, on_plugin_event: impl Fn(ComposerPluginEvent) + 'static,
        ) => {
            let eid = handle.editor_id;
            register_event_handler(eid, Rc::new(on_plugin_event));
            effect(move || {
                store.composer_editor_mounted.set(
                    !store.markdown_source_mode.get() && !store.composer_preview_mode.get(),
                );
            });
            cleanup(move || {
                unregister_event_handler(eid);
                let _ = store.composer_editor_mounted.try_set(false);
                let _ = store.composer_composing.try_set(false);
            });
            let bs = handle.bridge.clone();
            effect(move || {
                bs.enter_to_send.store(store.enter_to_send.get(), Ordering::Relaxed);
                bs.slash_menu_open.store(slash_menu_open.get(), Ordering::Relaxed);
                bs.emoji_open.store(store.composer_emoji_open.get(), Ordering::Relaxed);
                let is_editing = store.editing_message_id.get().is_some();
                let has_edit_or_quote = is_editing
                    || store.active_reply_target().is_some();
                bs.is_editing.store(is_editing, Ordering::Relaxed);
                bs.max_message_chars.store(store.effective_max_message_chars(), Ordering::Relaxed);
                bs.has_edit_or_quote.store(has_edit_or_quote, Ordering::Relaxed);
                bs.allow_quick_edit_up.store(
                    !has_edit_or_quote
                        && store.inline_editing_message_id.get().is_none()
                        && store.overlay.get().is_none(),
                    Ordering::Relaxed,
                );
                bs.mention_menu_open.store(mention_menu_open.get(), Ordering::Relaxed);
            });
            let (bm, bh) = (handle.bridge.clone(), handle.clone());
            effect(move || {
                bm.sync_mention_index(store.mention_names_memo.get());
                if let Some(tr) = sync_mention_marks_transaction(&bh.session.state(), &bm) {
                    let _ = bh.session.dispatch(tr);
                }
            });
            let eh = handle.clone();
            effect(move || {
                if store.markdown_source_mode.get() {
                    return;
                }
                if store.composer_draft.with(|d| eh.last_synced_md.with_untracked(|l| d != l)) {
                    store.composer_draft.with_untracked(|d| eh.set_from_markdown(d));
                }
            });
            for (chord, mode) in [
                ("shift+alt+x", MarkdownMode::Strike), ("shift+alt+9", MarkdownMode::Quote),
                ("shift+alt+8", MarkdownMode::Ul), ("shift+alt+7", MarkdownMode::Ol),
            ] {
                let h = handle.clone();
                on_key_with(chord, KeyOptions { when: When::Always, for_focus: true, ..Default::default() }, move |_| {
                    if h.session.is_focused() && !store.composer_preview_mode.get_untracked()
                        && !store.composer_composing.get_untracked() && !is_in_node_type(&h.session.state(), "codeBlock")
                    {
                        h.apply_mode(mode, store);
                    }
                });
            }
            {
                let h = handle.clone();
                on_key_with(
                    "mod+shift+u",
                    KeyOptions { when: When::Always, for_focus: true, ..Default::default() },
                    move |_| {
                        if h.session.is_focused()
                            && !store.composer_preview_mode.get_untracked()
                            && !store.composer_composing.get_untracked()
                            && !is_in_node_type(&h.session.state(), "codeBlock")
                            && !matches!(
                                store.overlay.get_untracked(),
                                Some(crate::state::ActiveOverlay::InsertLink)
                            )
                        {
                            crate::composer::open_insert_link_dialog(store);
                        }
                    },
                );
            }
            let (ah, seq_sig) = (handle, signal(store.composer_editor_action_seq.get_untracked()));
            effect(move || {
                if let Some((seq, act)) = store.composer_editor_action.get() && seq != seq_sig.get_untracked() {
                    seq_sig.set(seq);
                    ah.apply_editor_action(act, store);
                }
            });
        };
        #[allow(clippy::too_many_arguments)]
        pub fn composer_rich_editor_view(
            store: ClientStore, handle: ComposerRichHandle, is_compact: bool, body_size: f32, body_lh: f32,
            slash_dismissed_at: Signal<Option<usize>>, slash_selected_idx: LinkedSignal<usize>,
            mention_dismissed_at: Signal<Option<usize>>, mention_selected_idx: LinkedSignal<usize>,
        ) -> View => {
            let (hc, hs, hbc, hbv, sess, c) = (handle.clone(), handle.clone(), handle.clone(), handle.clone(), handle.session.clone(), is_compact as usize);
            cleanup(move || {
                let _ = store.composer_composing.try_set(false);
            });
            let bubble = when(move || hbc.should_show_bubble_menu(is_compact), move || composer_bubble_menu(store, hbv.clone()));
            let ph_fn = move || {
                let lbl = store.active_channel_meta_memo.with(|m| m.as_ref().map(|ch| {
                    store.tr_args(if ch.kind == "dm" { "nshComposerPlaceholderDm" } else { "nshComposerPlaceholderChannel" }, &[("name", &ch.name)])
                })).unwrap_or_else(|| store.tr_args("nshComposerPlaceholderChannel", &[("name", store.t("authAmbientChannelName"))]));
                Some(SharedString::from(lbl))
            };
            let blk_ph = move || Some(BTreeMap::from([
                ("heading".to_string(), store.tr("slashCommandHeading")),
                ("codeBlock".to_string(), store.tr("slashCommandCode")),
            ]));
            let ed = rich_editor()
                .test_id("composer-input")
                .w_full()
                .min_h(move || {
                    if !is_compact && store.composer_expanded.get() {
                        px(190.0)
                    } else {
                        px([44.0, 34.0][c])
                    }
                })
                .max_h(move || {
                    if !is_compact && store.composer_expanded.get() {
                        let wh = window().height.0;
                        let h = if wh > 0.0 { (wh * 0.44).clamp(240.0, 420.0) } else { 320.0 };
                        px(h)
                    } else {
                        px([220.0, 148.0][c])
                    }
                })
                .editor(Some(sess)).placeholder(ph_fn).placeholders(blk_ph).include_children(true)
                .paste_max_size(move || store.effective_max_upload_bytes())
                .styles(build_composer_rich_styles(body_size, body_lh, is_compact))
                .bubble_menu(bubble).bubble_menu_placement(Placement::Top).bubble_menu_offset(px(8.0))
                .on_composition_change(move |comp: &bool| store.composer_composing.set(*comp))
                .on_selection_change(move |sel: &RichEditorSelection| {
                    let (ns, txt) = ((sel.from as usize, sel.to as usize), hs.selected_plain_text());
                    batch(|| {
                        if store.composer_selection.get_untracked() != ns { store.composer_selection.set(ns); }
                        if store.composer_selected_text.with_untracked(|cur| cur != &txt) { store.composer_selected_text.set(txt); }
                        hs.bump_rev();
                    });
                })
                .on_change(move |_: &RichEditorChange| {
                    let next = hc.sync_to_store(store);
                    batch(|| {
                        match hc.active_slash_query_at_caret() {
                            Some((sp, _, _)) if slash_dismissed_at.get_untracked() != Some(sp) => slash_selected_idx.set(0),
                            None if slash_dismissed_at.get_untracked().is_some() => slash_dismissed_at.set(None),
                            _ => {}
                        }
                        match hc.active_mention_at_caret() {
                            Some((ap, _)) if mention_dismissed_at.get_untracked() != Some(ap) => mention_selected_idx.set(0),
                            None if mention_dismissed_at.get_untracked().is_some() => mention_dismissed_at.set(None),
                            _ => {}
                        }
                    });
                    if !next.trim().is_empty() { crate::live_api::send_typing_throttled(store); }
                })
                .on_paste_files(move |ev: &RichEditorPastedFiles| handle_pasted_files(store, ev));
            view().w_full().child(ed)
        };
        pub fn composer_code_context_bar(store: ClientStore, handle: ComposerRichHandle, compact: bool) -> View => {
            render_code_context_bar_inner(store, handle, None, compact)
        };
        fn render_code_context_bar_inner(
            store: ClientStore, handle: ComposerRichHandle, draft_override: Option<Signal<String>>, compact: bool,
        ) -> View => {
            const LANGS: [(&str, Option<&str>); 10] = [
                ("", None),
                ("Rust", Some("rust")),
                ("TS", Some("ts")),
                ("Python", Some("python")),
                ("Go", Some("go")),
                ("SQL", Some("sql")),
                ("JSON", Some("json")),
                ("Bash", Some("bash")),
                ("Diff", Some("diff")),
                ("YAML", Some("yaml")),
            ];
            let h_vis = handle.clone();
            let h_bar = handle;
            view().w_full().child(when(
                move || !store.markdown_source_mode.get() && (draft_override.is_some() || !store.composer_preview_mode.get()) && h_vis.is_in_code_block(),
                move || {
                    let touch = compact || store.viewport.get_untracked().is_touch;
                    let pill_h = [24.0, 34.0][touch as usize];
                    let hit_h = [24.0, 44.0][touch as usize];
                    let h_exit = h_bar.clone();
                    let mut chips = ui_row(4.0).items_center();
                    chips = chips.child(
                        ui_row(4.0).flex_shrink_0().pr(px(4.0))
                            .child(tide_icon(I::Code, 12.5, P::ink3()))
                            .child(text(store.t("composerCodeLanguageLabel")).text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(P::ink3())),
                    );
                    for (disp, lang_opt) in LANGS {
                        let (hl1, hl2, hl3, hl4) = (h_bar.clone(), h_bar.clone(), h_bar.clone(), h_bar.clone());
                        let is_sel = move |h: &ComposerRichHandle| {
                            let cur = h.active_code_block_language();
                            match (cur.as_deref(), lang_opt) {
                                (None, None) => true,
                                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                                _ => false,
                            }
                        };
                        let id_suf = lang_opt.unwrap_or("plain");
                        let lbl_view = if disp.is_empty() {
                            text(move || store.tr("composerCodeLanguagePlain"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || [P::ink2(), P::accent()][is_sel(&hl3) as usize])
                                .into_element()
                        } else {
                            text(disp)
                                .font_family(TideFontFamilies::MONO)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || [P::ink2(), P::accent()][is_sel(&hl3) as usize])
                                .into_element()
                        };
                        let inner = view().h(px(pill_h)).px(px(8.0)).rounded(px(6.0))
                            .bg(move || [P::surface(), P::accent_soft()][is_sel(&hl1) as usize])
                            .border_1().border_color(move || [P::line(), P::accent_border()][is_sel(&hl2) as usize])
                            .items_center().justify_center().child(lbl_view);
                        let btn = ui_pressable(&format!("composer-code-lang-{id_suf}"), move || {
                            if let Some(dr) = draft_override { hl4.set_code_block_language_for_draft(lang_opt, dr); }
                            else { hl4.set_code_block_language(lang_opt, store); }
                        }).flex_shrink_0().min_h(px(hit_h)).items_center().justify_center().child(inner);
                        chips = chips.child(btn);
                    }
                    let exit_inner = ui_row(4.0).h(px(pill_h)).px(px(8.0)).rounded(px(6.0))
                        .bg(P::surface()).border_1().border_color(P::line())
                        .hover(|st| st.bg(P::well()).border_color(P::line_strong()))
                        .child(tide_icon(I::CornerDownLeft, 11.5, P::ink2()))
                        .child(text(store.t("composerExitCodeBlock")).text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(P::ink2()));
                    let exit_btn = ui_pressable("composer-code-exit-btn", move || {
                        if let Some(dr) = draft_override { h_exit.exit_code_block_for_draft(dr); }
                        else { h_exit.exit_code_block(store); }
                    }).flex_shrink_0().min_h(px(hit_h)).items_center().justify_center().child(exit_inner);
                    ui_row(8.0).test_id("composer-code-context-bar").w_full()
                        .px(px([12.0, 8.0][draft_override.is_some() as usize])).py(px([5.0, 2.0][touch as usize]))
                        .bg(P::subtle()).border_b_1().border_color(P::line()).justify_between()
                        .child(scroll().horizontal().bounces(false).oarchat_horizontal_scroll().flex_1().min_w(px(0.0)).child(chips))
                        .child(exit_btn)
                },
            ))
        };
        pub fn composer_table_context_bar(store: ClientStore, handle: ComposerRichHandle, compact: bool) -> View => {
            render_table_context_bar_inner(store, handle, None, compact)
        };
        fn render_table_context_bar_inner(
            store: ClientStore, handle: ComposerRichHandle, draft_override: Option<Signal<String>>, compact: bool,
        ) -> View => {
            let h_vis = handle.clone();
            let h_bar = handle;
            view().w_full().child(when(
                move || !store.markdown_source_mode.get() && (draft_override.is_some() || !store.composer_preview_mode.get()) && h_vis.is_in_table(),
                move || {
                    let touch = compact || store.viewport.get_untracked().is_touch;
                    let pill_h = [24.0, 34.0][touch as usize];
                    let hit_h = [24.0, 44.0][touch as usize];
                    let mk_btn = |tid: &'static str, lbl_key: &'static str, cmd: &'static str, danger: bool| {
                        let hc = h_bar.clone();
                        let inner = view().h(px(pill_h)).px(px(8.0)).rounded(px(6.0))
                            .bg(P::surface()).border_1().border_color(if danger { P::danger_border() } else { P::line() })
                            .hover(move |st| st.bg(if danger { P::red_soft() } else { P::well() }))
                            .items_center().justify_center()
                            .child(text(store.t(lbl_key)).text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(if danger { P::red() } else { P::ink2() }));
                        ui_pressable(tid, move || {
                            if let Some(dr) = draft_override { hc.run_table_command_for_draft(cmd, dr); }
                            else { hc.run_table_command(cmd, store); }
                        }).flex_shrink_0().min_h(px(hit_h)).items_center().justify_center().child(inner)
                    };
                    let bar_row = ui_row(6.0).items_center()
                        .child(tide_icon(I::Table, 12.5, P::ink3()))
                        .child(mk_btn("composer-tbl-add-row", "tableAddRow", "addRowAfter", false))
                        .child(mk_btn("composer-tbl-del-row", "tableDeleteRow", "deleteRow", false))
                        .child(mk_btn("composer-tbl-add-col", "tableAddCol", "addColumnAfter", false))
                        .child(mk_btn("composer-tbl-del-col", "tableDeleteCol", "deleteColumn", false))
                        .child(view().w(px(1.0)).h(px(14.0)).bg(P::line_strong()))
                        .child(mk_btn("composer-tbl-delete", "tableDeleteTable", "deleteTable", true));
                    ui_row(0.0).test_id("composer-table-context-bar").w_full()
                        .px(px([12.0, 8.0][draft_override.is_some() as usize])).py(px([5.0, 2.0][touch as usize]))
                        .bg(P::subtle()).border_b_1().border_color(P::line())
                        .child(scroll().horizontal().bounces(false).oarchat_horizontal_scroll().w_full().child(bar_row))
                },
            ))
        };
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn commit_ime_and_run_inner(
            is_source_mode: bool,
            source_ref: ElementRef,
            rich_session: Option<EditorSession>,
            composing: Signal<bool>,
            pending: Stored<bool>,
            sync_before_run: impl Fn() + 'static,
            guard: impl Fn() -> bool + 'static,
            run: impl Fn() + 'static,
        ) => {
            let still_composing = move |sess: &Option<EditorSession>| {
                composing.try_get() == Some(true)
                    || (!is_source_mode && sess.as_ref().is_some_and(EditorSession::composing))
            };
            let was_composing = still_composing(&rich_session);
            if is_source_mode {
                source_ref.commit_composition();
            } else if was_composing && let Some(ref sess) = rich_session {
                // `nsh-base` 0.10.1 keeps `RichEditor`'s hidden input sink private without
                // exposing a direct `commit_composition()` method on `EditorSession` /
                // `RichEditorApi`, so blur triggers the platform's composition commit.
                sess.blur();
            }
            if !was_composing {
                sync_before_run();
                composing.set(false);
                run();
                return;
            }
            if pending.replace(true) {
                return;
            }
            drop(nsh_core::prelude::spawn(async move {
                // Wait up to 6 frames (~100ms) for the platform IME to deliver
                // `CompositionChange(false)` and the committed text change before syncing,
                // then one additional frame after composition ends so the committed `on_change`
                // update lands in `EditorSession` / `draft` without dropping the preedit phrase.
                let mut settled = false;
                for _ in 0..6 {
                    nsh_core::prelude::next_frame().await;
                    if !still_composing(&rich_session) {
                        settled = true;
                        break;
                    }
                }
                if settled {
                    nsh_core::prelude::next_frame().await;
                }
                if pending.try_with(|p| *p = false).is_none() {
                    return;
                }
                if !guard() {
                    return;
                }
                if still_composing(&rich_session) {
                    // Platform IME did not finish committing composition before the deadline:
                    // refuse to send truncated text or clear the composer (which would silently
                    // discard the uncommitted preedit phrase), and return focus to the editor.
                    if let Some(ref sess) = rich_session {
                        sess.focus();
                    }
                    return;
                }
                sync_before_run();
                composing.try_set(false);
                run();
            }));
        };
        fn apply_compact_mentions_raw(
            draft: Signal<String>,
            local_sel: Signal<(usize, usize)>,
            has_native_sel: Stored<bool>,
            choices: &[MentionChoice],
        ) => {
            if choices.is_empty() {
                return;
            }
            let mut tokens = Vec::with_capacity(choices.len());
            for choice in choices {
                let label = match choice {
                    MentionChoice::BroadcastAll { label, .. } => label.as_str(),
                    MentionChoice::Member { display_name, .. } => display_name.as_str(),
                };
                tokens.push(format!("@{}", crate::composer::escape_markdown_mention_label(label)));
            }
            let joined = tokens.join(" ");
            let cur = draft.get_untracked();
            let sel = if has_native_sel.get() {
                local_sel.get_untracked()
            } else {
                let e = cur.encode_utf16().count();
                (e, e)
            };
            let (rep_start_b, rep_end_b, leading_sp) =
                if let Some((at, caret_b, _)) = crate::composer::active_mention_query_at_caret(&cur, sel) {
                    (at, caret_b, false)
                } else {
                    let (s_u16, e_u16) = (sel.0.min(sel.1), sel.0.max(sel.1));
                    let sb = crate::composer::utf16_to_byte_offset(&cur, s_u16).min(cur.len());
                    let eb = crate::composer::utf16_to_byte_offset(&cur, e_u16).min(cur.len());
                    let sp = cur[..sb]
                        .chars()
                        .next_back()
                        .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}'));
                    (sb, eb, sp)
                };
            let (pfx, after) = (&cur[..rep_start_b], &cur[rep_end_b..]);
            let needs_sp = !after.starts_with(' ');
            let lead = if leading_sp { " " } else { "" };
            let ins = if needs_sp { format!("{lead}{joined} ") } else { format!("{lead}{joined}") };
            let next = format!("{pfx}{ins}{after}");
            let new_caret = pfx.encode_utf16().count()
                + ins.encode_utf16().count()
                + usize::from(!needs_sp);
            has_native_sel.replace(true);
            batch(|| {
                draft.set(next);
                local_sel.set((new_caret, new_caret));
            });
        };
        fn apply_compact_mention_raw(
            draft: Signal<String>,
            local_sel: Signal<(usize, usize)>,
            has_native_sel: Stored<bool>,
            choice: &MentionChoice,
        ) => {
            apply_compact_mentions_raw(draft, local_sel, has_native_sel, std::slice::from_ref(choice));
        };
        #[allow(clippy::too_many_arguments)]
        fn render_compact_mention_popup(
            store: ClientStore, anchor: ElementRef, compact: bool, for_thread: bool,
            open: Signal<bool>, inline_memo: Memo<Option<(usize, String)>>,
            local_q: Signal<String>, local_online: Signal<bool>,
            sel_idx: LinkedSignal<usize>, dis_at: Signal<Option<usize>>,
            on_pick: Rc<dyn Fn(&MentionChoice)>,
        ) -> impl IntoElement => when(move || open.get(), move || {
            let pick_outer = on_pick.clone();
            let profile = store.viewport.get_untracked();
            let dismiss = move || {
                if let Some((ap, _)) = inline_memo.get_untracked() {
                    dis_at.set(Some(ap));
                }
                batch(|| {
                    open.set(false);
                    local_online.set(false);
                });
            };
            if compact {
                let q_memo = computed(move || {
                    let (_, q) = inline_memo.get()?;
                    let res = crate::mention_picker::collect_mention_results_for_target(
                        store, &q, false, for_thread,
                    );
                    (!res.is_empty()).then_some((q, res))
                });
                let pick_m = Rc::new(move |ch: &MentionChoice| {
                    sel_idx.set(0);
                    dis_at.set(None);
                    local_online.set(false);
                    open.set(false);
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    pick_outer(ch);
                });
                let expand_m = Rc::new(move |q: String| {
                    dis_at.set(None);
                    local_online.set(false);
                    open.set(false);
                    crate::mention_picker::open_mobile_mention_sheet(store, for_thread, q);
                });
                return overlay().anchor(&anchor).placement(Placement::Top).align(Align::Start).offset(Points(6.0)).margin(Points(8.0))
                    .on_press_outside(move |_: &Point<Points>| dismiss())
                    .on_cancel(move |_: &()| {
                        store.mark_escape_consumed();
                        dismiss();
                    })
                    .child(crate::mention_picker::mobile_inline_mention_strip(
                        store,
                        profile,
                        crate::mention_picker::DesktopMentionIds::COMPACT,
                        q_memo,
                        for_thread,
                        pick_m,
                        expand_m,
                    ));
            }
            let pick_d = Rc::new(move |ch: &MentionChoice| {
                sel_idx.set(0);
                dis_at.set(None);
                local_online.set(false);
                open.set(false);
                store.trigger_haptic(nsh_core::Haptic::Selection);
                pick_outer(ch);
            });
            let dismiss_d = Rc::new(dismiss);
            overlay().anchor(&anchor).placement(Placement::Top).align(Align::Start).offset(Points(6.0)).margin(Points(8.0))
                .on_press_outside(move |_: &Point<Points>| dismiss())
                .on_cancel(move |_: &()| {
                    store.mark_escape_consumed();
                    dismiss();
                })
                .child(crate::mention_picker::desktop_mention_popover_surface(
                    store,
                    profile,
                    crate::mention_picker::DesktopMentionIds::COMPACT,
                    for_thread,
                    local_q,
                    local_online,
                    sel_idx,
                    pick_d,
                    dismiss_d,
                ))
        });
        #[allow(clippy::too_many_arguments)]
        pub fn compact_markdown_editor(
            store: ClientStore, test_id: &'static str, handle: CompactEditorHandle, draft: Signal<String>, composing: Signal<bool>,
            placeholder: String, compact: bool, min_h: f32, max_h: f32,
            paste_scope: Option<crate::state::ComposerScope>,
            on_submit: Rc<dyn Fn()>, on_escape: Option<Rc<dyn Fn()>>,
        ) -> View => compact_markdown_editor_ext(
            store, test_id, handle, draft, composing, placeholder, compact, min_h, max_h, paste_scope, false, on_submit, on_escape,
        );
        #[allow(clippy::too_many_arguments)]
        pub fn compact_markdown_editor_ext(
            store: ClientStore, test_id: &'static str, handle: CompactEditorHandle, draft: Signal<String>, composing: Signal<bool>,
            placeholder: String, compact: bool, min_h: f32, max_h: f32,
            paste_scope: Option<crate::state::ComposerScope>, auto_focus: bool,
            on_submit: Rc<dyn Fn()>, on_escape: Option<Rc<dyn Fn()>>,
        ) -> View => {
            const MAX_EMPTY_INLINE_MENTION_QUERY_CHARS: usize = 24;
            let for_thread = paste_scope == Some(crate::state::ComposerScope::Thread);
            let ph_rich = placeholder.clone();
            let ph_src = placeholder;
            let (sub_r, sub_s) = (on_submit.clone(), on_submit);
            let (esc_r, esc_s) = (on_escape.clone(), on_escape);
            view().w_full().child(dynamic(move || {
                let vp = store.viewport.get_untracked();
                let is_touch_kb = vp.is_touch;
                let bsz = vp.chat_body_size();
                let blh = vp.chat_line_height_px();
                let box_ref = element_ref();
                let (local_q, local_online, ment_dis) = (signal(String::new()), signal(false), signal(None::<usize>));
                let ment_sel = linked_signal(move || {
                    let _ = local_q.get();
                    let _ = local_online.get();
                    0usize
                });

                if store.markdown_source_mode.get() {
                    handle.clear_rich();
                    let iref = handle.source_ref;
                    let rk = iref;
                    let focused = signal(false);
                    if auto_focus {
                        let fref = iref;
                        drop(nsh_core::prelude::spawn(async move {
                            nsh_core::prelude::next_frame().await;
                            fref.focus();
                        }));
                    }
                    let init_u16 = draft.with_untracked(|d| d.encode_utf16().count());
                    let local_sel: Signal<(usize, usize)> = signal((init_u16, init_u16));
                    let has_native_sel: Stored<bool> = stored(false);
                    let last_native_sel: Stored<(usize, usize)> = stored((init_u16, init_u16));
                    let controlled_sel: Signal<(u32, u32)> = signal((init_u16 as u32, init_u16 as u32));
                    effect(move || {
                        let sel = local_sel.get();
                        if sel != last_native_sel.get() {
                            last_native_sel.replace(sel);
                            controlled_sel.set((sel.0 as u32, sel.1 as u32));
                        }
                    });
                    let thread_ins_id = (paste_scope == Some(crate::state::ComposerScope::Thread)).then(|| {
                        let id = NEXT_COMPOSER_EDITOR_ID.fetch_add(1, Ordering::Relaxed);
                        register_thread_mention_inserter(
                            id,
                            draft,
                            Rc::new(move |choices| {
                                apply_compact_mentions_raw(draft, local_sel, has_native_sel, choices);
                                rk.focus();
                            }),
                        );
                        id
                    });
                    cleanup(move || {
                        if let Some(id) = thread_ins_id {
                            unregister_thread_mention_inserter(id);
                        }
                        let _ = composing.try_set(false);
                    });
                    let pending_paste_tbl: Stored<Option<crate::composer::PendingSourcePaste>> = stored(None);
                    let inline_memo: Memo<Option<(usize, String)>> = computed(move || {
                        let sel_opt = has_native_sel.get().then(|| local_sel.get());
                        let (ap, _, q) = draft.with(|d| {
                            let sel = sel_opt.unwrap_or_else(|| {
                                let e = d.encode_utf16().count();
                                (e, e)
                            });
                            crate::composer::active_mention_query_at_caret(d, sel)
                        })?;
                        if ment_dis.get() == Some(ap) { return None; }
                        Some((ap, q))
                    });
                    let last_inline: Stored<Option<(usize, String)>> = stored(None);
                    effect(move || {
                        let inline = inline_memo.get();
                        if last_inline.get() == inline {
                            return;
                        }
                        last_inline.replace(inline.clone());
                        if let Some((_, ref iq)) = inline {
                            if local_q.get_untracked() != *iq {
                                local_q.set(iq.clone());
                            }
                        } else {
                            if !local_q.with_untracked(String::is_empty) {
                                local_q.set(String::new());
                            }
                            if local_online.get_untracked() {
                                local_online.set(false);
                            }
                        }
                    });
                    let ment_open = signal(false);
                    effect(move || {
                        let open = if let Some((_, ref iq)) = inline_memo.get() {
                            let has_matches =
                                !crate::mention_picker::collect_mention_results_for_target(
                                    store, iq, false, for_thread,
                                )
                                .is_empty();
                            has_matches || (!compact && iq.chars().count() <= MAX_EMPTY_INLINE_MENTION_QUERY_CHARS)
                        } else {
                            false
                        };
                        ment_open.set(open);
                    });
                    let sub_k = sub_s.clone();
                    let sub_m = sub_s.clone();
                    let esc_k = esc_s.clone();
                    let has_esc = esc_k.is_some();
                    let key_opts = KeyOptions { when: When::Always, for_focus: true, ..Default::default() };

                    let active_mention = move || {
                        let sel_opt = has_native_sel.get().then(|| local_sel.get_untracked());
                        draft.with_untracked(|d| {
                            let sel = sel_opt.unwrap_or_else(|| {
                                let e = d.encode_utf16().count();
                                (e, e)
                            });
                            crate::composer::active_mention_query_at_caret(d, sel)
                        })
                    };
                    let ment_keys = when(
                        move || focused.get() && !composing.get() && ment_open.get(),
                        move || {
                            on_key_with("down", KeyOptions { repeat: true, ..key_opts }, move |_| {
                                let q = local_q.get_untracked();
                                let online_only = local_online.get_untracked();
                                let ch = crate::mention_picker::collect_mention_results_for_target(
                                    store, &q, online_only, for_thread,
                                ).choices_only();
                                if !ch.is_empty() { ment_sel.set(wrap_idx(ment_sel.get_untracked(), ch.len(), 1)); }
                            });
                            on_key_with("up", KeyOptions { repeat: true, ..key_opts }, move |_| {
                                let q = local_q.get_untracked();
                                let online_only = local_online.get_untracked();
                                let ch = crate::mention_picker::collect_mention_results_for_target(
                                    store, &q, online_only, for_thread,
                                ).choices_only();
                                if !ch.is_empty() { ment_sel.set(wrap_idx(ment_sel.get_untracked(), ch.len(), -1)); }
                            });
                            let confirm_m = move || {
                                let q = local_q.get_untracked();
                                let online_only = local_online.get_untracked();
                                let ch = crate::mention_picker::collect_mention_results_for_target(
                                    store, &q, online_only, for_thread,
                                ).choices_only();
                                if !ch.is_empty() {
                                    let idx = ment_sel.get_untracked().min(ch.len() - 1);
                                    ment_sel.set(0);
                                    ment_dis.set(None);
                                    local_online.set(false);
                                    ment_open.set(false);
                                    apply_compact_mention_raw(draft, local_sel, has_native_sel, &ch[idx]);
                                }
                            };
                            on_key_with("enter", key_opts, move |_| confirm_m());
                            on_key_with("tab", key_opts, move |_| confirm_m());
                            view()
                        },
                    );
                    let mod_submit_keys = when(
                        move || focused.get() && !composing.get(),
                        move || {
                            let apply_compact_md = move |mode: MarkdownMode| {
                                let cur = draft.get_untracked();
                                let mut sel = if has_native_sel.get() {
                                    local_sel.get_untracked()
                                } else {
                                    let e = cur.encode_utf16().count();
                                    (e, e)
                                };
                                if sel == (0, 0)
                                    && !cur.is_empty()
                                    && matches!(mode, MarkdownMode::Bold | MarkdownMode::Italic | MarkdownMode::Strike | MarkdownMode::Code)
                                {
                                    let e = cur.encode_utf16().count();
                                    sel = (e, e);
                                }
                                let r = oarchat_markdown::apply_markdown(&cur, sel.0, sel.1, mode);
                                has_native_sel.replace(true);
                                batch(|| {
                                    draft.set(r.message);
                                    local_sel.set((r.sel_start_u16, r.sel_end_u16));
                                });
                            };
                            on_key_with("mod+b", key_opts, move |_| apply_compact_md(MarkdownMode::Bold));
                            on_key_with("mod+i", key_opts, move |_| apply_compact_md(MarkdownMode::Italic));
                            on_key_with("mod+alt+c", key_opts, move |_| apply_compact_md(MarkdownMode::Code));
                            on_key_with("mod+e", key_opts, move |_| apply_compact_md(MarkdownMode::Code));
                            on_key_with("shift+alt+x", key_opts, move |_| apply_compact_md(MarkdownMode::Strike));
                            on_key_with("shift+alt+9", key_opts, move |_| apply_compact_md(MarkdownMode::Quote));
                            on_key_with("shift+alt+8", key_opts, move |_| apply_compact_md(MarkdownMode::Ul));
                            on_key_with("shift+alt+7", key_opts, move |_| apply_compact_md(MarkdownMode::Ol));
                            let s_mod = sub_m.clone();
                            on_key_with("mod+enter", key_opts, move |_| {
                                if !composing.get_untracked() {
                                    rk.commit_composition();
                                    composing.set(false);
                                    s_mod();
                                }
                            });
                            view()
                        },
                    );
                    let esc_keys = when(
                        move || focused.get() && !composing.get() && (ment_open.get() || has_esc),
                        move || {
                            let ef = esc_k.clone();
                            on_key_with("escape", key_opts, move |_| {
                                if ment_open.get_untracked() {
                                    if let Some((ap, _, _)) = active_mention() {
                                        ment_dis.set(Some(ap));
                                    }
                                    batch(|| {
                                        ment_open.set(false);
                                        local_online.set(false);
                                    });
                                    store.mark_escape_consumed();
                                } else if let Some(ref cb) = ef {
                                    store.mark_escape_consumed();
                                    cb();
                                }
                            });
                            view()
                        },
                    );

                    let pop = render_compact_mention_popup(
                        store, box_ref, compact, for_thread, ment_open, inline_memo, local_q, local_online, ment_sel, ment_dis,
                        Rc::new(move |ch| apply_compact_mention_raw(draft, local_sel, has_native_sel, ch)),
                    );
                    let inp = input().test_id(test_id).element_ref(&iref).multiline(true).auto_correct(false)
                        .w_full().min_h(px(min_h)).max_h(px(max_h)).py(px(4.0))
                        .bg(P::transparent()).font_family(TideFontFamilies::MONO)
                        .text_size(px((bsz - 1.0).max(13.0))).line_height(px(blh)).text_color(P::ink())
                        .paste_max_size(move || store.effective_max_upload_bytes())
                        .value(move || draft.get())
                        .selected_range(move || controlled_sel.get())
                        .placeholder(ph_src.clone())
                        .submit_behavior(move || {
                            if !is_touch_kb && store.enter_to_send.get() && !ment_open.get() {
                                SubmitBehavior::Submit
                            } else {
                                SubmitBehavior::Newline
                            }
                        })
                        .on_focus(move |_: &()| focused.set(true))
                        .on_blur(move |_: &()| focused.set(false))
                        .on_submit(move |_: &str| {
                            if !is_touch_kb
                                && !composing.get_untracked()
                                && !ment_open.get_untracked()
                                && store.enter_to_send.get_untracked()
                            {
                                rk.commit_composition();
                                composing.set(false);
                                sub_k();
                            }
                        })
                        .on_change(move |v: &str| {
                            let (next, paste_sel) = if let Some(pending) = pending_paste_tbl.with(Option::take) {
                                crate::composer::apply_pending_source_paste(v, pending)
                            } else {
                                (v.to_string(), None)
                            };
                            let eff_sel = paste_sel.unwrap_or_else(|| {
                                if has_native_sel.get() {
                                    local_sel.get_untracked()
                                } else {
                                    let e = next.encode_utf16().count();
                                    (e, e)
                                }
                            });
                            let clear_dis = ment_dis.get_untracked().is_some()
                                && crate::composer::active_mention_query_at_caret(&next, eff_sel).is_none();
                            batch(|| {
                                draft.set(next);
                                if let Some(ns) = paste_sel {
                                    has_native_sel.replace(true);
                                    local_sel.set(ns);
                                }
                                if clear_dis {
                                    ment_dis.set(None);
                                }
                            });
                        })
                        .on_composition_change(move |c: &Composition| composing.set(c.composing))
                        .on_selection_change(move |sel: &nsh_core::element::Selection| {
                            let ns = (sel.start as usize, sel.end as usize);
                            has_native_sel.replace(true);
                            last_native_sel.replace(ns);
                            if local_sel.get_untracked() != ns {
                                local_sel.set(ns);
                            }
                            if ment_dis.get_untracked().is_some()
                                && draft.with_untracked(|d| crate::composer::active_mention_query_at_caret(d, ns).is_none())
                            {
                                ment_dis.set(None);
                            }
                        })
                        .on_paste(move |ev: &PasteEvent| {
                            let too_large: Vec<(String, Option<u64>)> = ev
                                .too_large
                                .iter()
                                .map(|f| (f.name.clone(), (f.len > 0).then_some(f.len)))
                                .collect();
                            if let Some(scope) = paste_scope {
                                let pasted: Vec<crate::composer::PastedAttachmentInput<'_>> = ev
                                    .files
                                    .iter()
                                    .map(|f| crate::composer::PastedAttachmentInput {
                                        name: &f.name,
                                        mime: &f.mime,
                                        data: &f.data,
                                    })
                                    .collect();
                                crate::composer::handle_pasted_attachments_with_too_large(
                                    store,
                                    scope,
                                    &pasted,
                                    &ev.uris,
                                    &too_large,
                                );
                            }
                            let cur = draft.get_untracked();
                            let sel = if has_native_sel.get() {
                                local_sel.get_untracked()
                            } else {
                                let e = cur.encode_utf16().count();
                                (e, e)
                            };
                            if let Some(url_paste) = crate::composer::prepare_source_url_wrap_paste(&cur, sel, &ev.text) {
                                pending_paste_tbl.replace(Some(url_paste));
                            } else if let Some(tbl_paste) = crate::composer::prepare_source_table_paste(sel, &ev.text) {
                                pending_paste_tbl.replace(Some(tbl_paste));
                            }
                        });
                    return view().key("compact-editor-source").element_ref(&box_ref).w_full().flex_col()
                        .child(ment_keys).child(mod_submit_keys).child(esc_keys).child(pop).child(inp);
                }

                let h = ComposerRichHandle::new(&draft.get_untracked(), is_touch_kb, store.enter_to_send.get_untracked());
                let eid = h.editor_id;
                let h_reg = h.clone();
                handle.bind_rich(h.session.clone(), Rc::new(move || { h_reg.sync_to_draft(draft); }));
                if auto_focus {
                    let focus_sess = h.session.clone();
                    drop(nsh_core::prelude::spawn(async move {
                        nsh_core::prelude::next_frame().await;
                        focus_sess.focus();
                    }));
                }
                let h_ins = h.clone();
                let thread_ins_id = (paste_scope == Some(crate::state::ComposerScope::Thread)).then(|| {
                    let id = NEXT_COMPOSER_EDITOR_ID.fetch_add(1, Ordering::Relaxed);
                    register_thread_mention_inserter(
                        id,
                        draft,
                        Rc::new(move |choices| {
                            if draft.with_untracked(|d| h_ins.last_synced_md.with_untracked(|l| d != l)) {
                                draft.with_untracked(|d| h_ins.set_from_markdown(d));
                            }
                            let labels: Vec<&str> = choices
                                .iter()
                                .map(|ch| match ch {
                                    MentionChoice::BroadcastAll { label, .. } => label.as_str(),
                                    MentionChoice::Member { display_name, .. } => display_name.as_str(),
                                })
                                .collect();
                            h_ins.apply_mentions_to_draft(&labels, draft);
                        }),
                    );
                    id
                });
                let h_ment = h.clone();
                let inline_memo: Memo<Option<(usize, String)>> = computed(move || {
                    let (ap, q) = h_ment.active_mention_at_caret()?;
                    if ment_dis.get() == Some(ap) { return None; }
                    Some((ap, q))
                });
                let last_inline: Stored<Option<(usize, String)>> = stored(None);
                effect(move || {
                    let inline = inline_memo.get();
                    if last_inline.get() == inline {
                        return;
                    }
                    last_inline.replace(inline.clone());
                    if let Some((_, ref iq)) = inline {
                        if local_q.get_untracked() != *iq {
                            local_q.set(iq.clone());
                        }
                    } else {
                        if !local_q.with_untracked(String::is_empty) {
                            local_q.set(String::new());
                        }
                        if local_online.get_untracked() {
                            local_online.set(false);
                        }
                    }
                });
                let ment_open = signal(false);
                effect(move || {
                    let open = if let Some((_, ref iq)) = inline_memo.get() {
                        let has_matches =
                            !crate::mention_picker::collect_mention_results_for_target(
                                store, iq, false, for_thread,
                            )
                            .is_empty();
                        has_matches || (!compact && iq.chars().count() <= MAX_EMPTY_INLINE_MENTION_QUERY_CHARS)
                    } else {
                        false
                    };
                    ment_open.set(open);
                });
                let h_ev = h.clone();
                let sub_cb = sub_r.clone();
                let esc_cb = esc_r.clone();
                register_event_handler(eid, Rc::new(move |ev| match ev {
                    ComposerPluginEvent::MentionMove(d) => {
                        let q = local_q.get_untracked();
                        let online_only = local_online.get_untracked();
                        let ch = crate::mention_picker::collect_mention_results_for_target(
                            store, &q, online_only, for_thread,
                        ).choices_only();
                        if !ch.is_empty() { ment_sel.set(wrap_idx(ment_sel.get_untracked(), ch.len(), d)); }
                    }
                    ComposerPluginEvent::MentionDismiss => {
                        if let Some((ap, _)) = inline_memo.get_untracked().or_else(|| h_ev.active_mention_at_caret()) {
                            ment_dis.set(Some(ap));
                        }
                        batch(|| {
                            ment_open.set(false);
                            local_online.set(false);
                        });
                        store.mark_escape_consumed();
                    }
                    ComposerPluginEvent::MentionConfirm => {
                        let q = local_q.get_untracked();
                        let online_only = local_online.get_untracked();
                        let ch = crate::mention_picker::collect_mention_results_for_target(
                            store, &q, online_only, for_thread,
                        ).choices_only();
                        if !ch.is_empty() {
                            let idx = ment_sel.get_untracked().min(ch.len() - 1);
                            let lbl = match &ch[idx] {
                                MentionChoice::BroadcastAll { label, .. } => label.clone(),
                                MentionChoice::Member { display_name, .. } => display_name.clone(),
                            };
                            ment_sel.set(0);
                            ment_dis.set(None);
                            local_online.set(false);
                            ment_open.set(false);
                            h_ev.apply_mention_to_draft(&lbl, draft);
                        }
                    }
                    ComposerPluginEvent::ToggleMode(m) => {
                        h_ev.apply_mode_for_draft(m, draft);
                    }
                    ComposerPluginEvent::SendMessage => {
                        if !composing.get_untracked() && !h_ev.session.composing() {
                            h_ev.sync_to_draft(draft);
                            sub_cb();
                        }
                    }
                    ComposerPluginEvent::EscapeDismiss => {
                        store.mark_escape_consumed();
                        if let Some(ref ef) = esc_cb { ef(); }
                    }
                    _ => {}
                }));
                cleanup(move || {
                    unregister_event_handler(eid);
                    if let Some(id) = thread_ins_id {
                        unregister_thread_mention_inserter(id);
                    }
                    handle.clear_rich();
                    let _ = composing.try_set(false);
                });
                let br = h.bridge.clone();
                let hm = h.clone();
                let has_esc = esc_r.is_some();
                effect(move || {
                    br.enter_to_send.store(store.enter_to_send.get(), Ordering::Relaxed);
                    br.has_edit_or_quote.store(has_esc, Ordering::Relaxed);
                    br.mention_menu_open.store(ment_open.get(), Ordering::Relaxed);
                    br.sync_mention_index(store.mention_names_memo.get());
                    if let Some(tr) = sync_mention_marks_transaction(&hm.session.state(), &br) {
                        let _ = hm.session.dispatch(tr);
                    }
                });
                let h_sync = h.clone();
                effect(move || {
                    if draft.with(|d| h_sync.last_synced_md.with_untracked(|l| d != l)) {
                        draft.with_untracked(|d| h_sync.set_from_markdown(d));
                    }
                });
                let h_pick = h.clone();
                let pop = render_compact_mention_popup(
                    store, box_ref, compact, for_thread, ment_open, inline_memo, local_q, local_online, ment_sel, ment_dis,
                    Rc::new(move |ch| {
                        let lbl = match ch {
                            MentionChoice::BroadcastAll { label, .. } => label.as_str(),
                            MentionChoice::Member { display_name, .. } => display_name.as_str(),
                        };
                        h_pick.apply_mention_to_draft(lbl, draft);
                    }),
                );
                let code_bar = render_code_context_bar_inner(store, h.clone(), Some(draft), compact);
                let tbl_bar = render_table_context_bar_inner(store, h.clone(), Some(draft), compact);
                let (h_chg, h_sel, sess, ph_t) = (h.clone(), h.clone(), h.session.clone(), ph_rich.clone());
                let ed = rich_editor().test_id(test_id).w_full().min_h(px(min_h)).max_h(px(max_h))
                    .editor(Some(sess))
                    .paste_max_size(move || store.effective_max_upload_bytes())
                    .placeholder(move || Some(SharedString::from(ph_t.clone())))
                    .styles(build_composer_rich_styles(bsz, blh, compact))
                    .on_composition_change(move |c: &bool| composing.set(*c))
                    .on_selection_change(move |_: &RichEditorSelection| h_sel.bump_rev())
                    .on_change(move |_: &RichEditorChange| {
                        h_chg.sync_to_draft(draft);
                        match h_chg.active_mention_at_caret() {
                            Some((ap, _)) if ment_dis.get_untracked() != Some(ap) => ment_sel.set(0),
                            None if ment_dis.get_untracked().is_some() => ment_dis.set(None),
                            _ => {}
                        }
                    })
                    .on_paste_files(move |ev: &RichEditorPastedFiles| {
                        let too_large: Vec<(String, Option<u64>)> = ev
                            .too_large
                            .iter()
                            .map(|f| (f.name.clone(), (f.size > 0).then_some(f.size)))
                            .collect();
                        if let Some(scope) = paste_scope {
                            let pasted: Vec<crate::composer::PastedAttachmentInput<'_>> = ev
                                .files
                                .iter()
                                .map(|f| crate::composer::PastedAttachmentInput {
                                    name: &f.name,
                                    mime: &f.mime,
                                    data: &f.data,
                                })
                                .collect();
                            crate::composer::handle_pasted_attachments_with_too_large(
                                store,
                                scope,
                                &pasted,
                                &ev.uris,
                                &too_large,
                            );
                        }
                    });
                view().key("compact-editor-rich").element_ref(&box_ref).w_full().flex_col().child(pop).child(code_bar).child(tbl_bar).child(ed)
            }))
        };
        fn handle_pasted_files(store: ClientStore, ev: &RichEditorPastedFiles) => {
            let pasted: Vec<crate::composer::PastedAttachmentInput<'_>> = ev
                .files
                .iter()
                .map(|f| crate::composer::PastedAttachmentInput {
                    name: &f.name,
                    mime: &f.mime,
                    data: &f.data,
                })
                .collect();
            let too_large: Vec<(String, Option<u64>)> = ev
                .too_large
                .iter()
                .map(|f| (f.name.clone(), (f.size > 0).then_some(f.size)))
                .collect();
            crate::composer::handle_pasted_attachments_with_too_large(
                store,
                crate::state::ComposerScope::Main,
                &pasted,
                &ev.uris,
                &too_large,
            );
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_mention_spans_distinguishes_broadcast_self_and_members_with_utf16_offsets() {
        let mk = |name: &str| crate::state::MemberItem {
            id: uuid::Uuid::new_v4(),
            display_name: name.to_string(),
            email: String::new(),
            role: "member".to_string(),
            title: String::new(),
            status_emoji: None,
            status_text: None,
            status_expires_at: None,
            avatar_url: None,
            online: true,
            last_active: String::new(),
            last_active_at: None,
            deactivated: false,
        };
        let idx = crate::state::MentionNameIndex::build(
            &[mk("Alice Smith"), mk("Alice"), mk("Bob")],
            "Bob",
        );
        let text = "🚀 @all hi @Alice Smith and @Bob";
        let spans = find_mention_spans(text, &idx);
        assert_eq!(spans.len(), 3);
        // 🚀 is 2 UTF-16 code units + space = offset 3
        assert_eq!(spans[0], (3, 7, "broadcast")); // @all
        assert_eq!(spans[1], (11, 23, "member")); // @Alice Smith (longest match wins)
        assert_eq!(spans[2], (28, 32, "broadcast")); // @Bob (self mention emphasized)
    }

    #[test]
    fn mention_mark_sync_applies_live_pills_and_serializes_clean_markdown() {
        let bridge = ComposerPluginBridge::new(false, true);
        let mk = |name: &str| crate::state::MemberItem {
            id: uuid::Uuid::new_v4(),
            display_name: name.to_string(),
            email: String::new(),
            role: "member".to_string(),
            title: String::new(),
            status_emoji: None,
            status_text: None,
            status_expires_at: None,
            avatar_url: None,
            online: true,
            last_active: String::new(),
            last_active_at: None,
            deactivated: false,
        };
        bridge.sync_mention_index(std::sync::Arc::new(crate::state::MentionNameIndex::build(
            &[mk("Alice"), mk("Bob")],
            "Alice",
        )));
        let starter = kit::starter_kit().configure(json!({
            "trailingNode": false,
            "typography": false
        }));
        let manager = ExtensionManager::with_core(vec![starter, mention_mark_extension()])
            .expect("valid test schema");
        let schema = manager.schema().clone();
        let doc = MarkdownFormat::default()
            .parse(&schema, "Hi @all and @Bob\n\n```rust\n@all\n```")
            .expect("parse markdown");
        let state = EditorState::create(EditorStateConfig::new(schema).doc(doc)).unwrap();
        let tr = sync_mention_marks_transaction(&state, &bridge)
            .expect("must emit mention sync transaction");
        assert_eq!(tr.get_meta(ADD_TO_HISTORY), Some(&Value::Bool(false)));
        let next = state.apply(tr).expect("apply mention sync");
        // Second sync is a pure no-op
        assert!(sync_mention_marks_transaction(&next, &bridge).is_none());

        // Serialized Markdown preserves plain `@all` and `@Bob` without extra syntax
        let serialized = serialize_doc_to_markdown(next.doc());
        assert!(
            serialized.contains("Hi @all and @Bob"),
            "serialized markdown must remain pure standard Markdown, got: {serialized:?}"
        );
        // Code block `@all` must NOT receive mention marks
        let code_node = next.doc().child(1);
        assert_eq!(code_node.ty().name(), "codeBlock");
        assert!(
            code_node.child(0).marks().is_empty(),
            "code block text must never receive mention pill marks"
        );
    }

    #[test]
    fn clipboard_parser_converts_tsv_spreadsheet_into_rich_table_slice() {
        let bridge = Arc::new(ComposerPluginBridge::new(false, true));
        let plugin = OarChatComposerPlugin {
            editor_id: 999_999,
            bridge,
        };
        let starter = kit::starter_kit().configure(json!({
            "trailingNode": false,
            "typography": false
        }));
        let manager = ExtensionManager::with_core(vec![starter, kit::table_kit()])
            .expect("valid table schema");
        let schema = manager.schema().clone();
        let state = EditorState::create(EditorStateConfig::new(schema)).unwrap();
        let at = state.selection().resolved_from().clone();
        let slice = plugin
            .clipboard_text_parser(&state, "Name\tLatency\nNSH\t12ms", &at, false)
            .expect("TSV spreadsheet must parse into table Slice");
        assert_eq!(slice.content.child(0).ty().name(), "table");
        // Plain paste must NOT hijack text
        assert!(
            plugin
                .clipboard_text_parser(&state, "Name\tLatency\nNSH\t12ms", &at, true)
                .is_none()
        );
    }

    #[test]
    fn clipboard_parser_wraps_selected_text_into_link_when_pasting_url() {
        let bridge = Arc::new(ComposerPluginBridge::new(false, true));
        let plugin = OarChatComposerPlugin {
            editor_id: 999_998,
            bridge,
        };
        let starter = kit::starter_kit().configure(json!({
            "trailingNode": false,
            "typography": false
        }));
        let manager = ExtensionManager::with_core(vec![starter]).expect("valid schema");
        let schema = manager.schema().clone();
        let doc = MarkdownFormat::default()
            .parse(&schema, "请看设计文档")
            .expect("parse text");
        let mut cfg = EditorStateConfig::new(schema);
        cfg.doc = Some(doc);
        let base_state = EditorState::create(cfg).unwrap();
        // Select "设计文档" (positions 3..7 inside paragraph starting at 1)
        let mut tr = base_state.tr();
        let sel = TextSelection::create(tr.doc(), 3, Some(7));
        tr.set_selection(sel);
        let state = base_state.apply(tr).expect("apply selection");
        let at = state.selection().resolved_from().clone();

        let slice = plugin
            .clipboard_text_parser(&state, "https://oarchat.com/docs", &at, false)
            .expect("pasting URL over selected text must produce linked Slice");
        assert_eq!(slice.content.child_count(), 1);
        let node = slice.content.child(0);
        assert_eq!(node.text(), Some("设计文档"));
        assert!(
            node.marks().iter().any(|m| {
                m.ty.name() == "link"
                    && m.attrs.get("href").and_then(|v| v.as_str())
                        == Some("https://oarchat.com/docs")
            }),
            "pasted URL slice must attach link mark with href"
        );

        // Plain paste or non-URL filename must NOT convert selection into a link
        assert!(
            plugin
                .clipboard_text_parser(&state, "https://oarchat.com/docs", &at, true)
                .is_none()
        );
        assert!(
            plugin
                .clipboard_text_parser(&state, "main.rs", &at, false)
                .is_none()
        );
    }

    #[test]
    fn wysiwyg_roundtrips_callouts_spoilers_and_details_without_escaping_corruption() {
        let starter = kit::starter_kit().configure(json!({
            "trailingNode": false,
            "typography": false
        }));
        let manager = ExtensionManager::with_core(vec![starter]).expect("valid schema");
        let schema = manager.schema().clone();
        // Simulate user typing Callout + Spoiler + CodeBlock in WYSIWYG RichEditor
        let raw = "> [!WARNING] Freeze\n> See ||**bold** secret||\n\n```md\n> [!NOTE]\n```";
        let doc = MarkdownFormat::default()
            .parse(&schema, raw)
            .expect("parse raw");
        let serialized = serialize_doc_to_markdown(&doc);
        let parsed = oarchat_markdown::parse_message(&serialized);
        assert!(
            matches!(
                &parsed.blocks[0],
                oarchat_markdown::MarkdownBlock::Callout {
                    kind: oarchat_markdown::CalloutKind::Warning,
                    title: Some(t),
                    blocks,
                } if t == "Freeze" && !blocks.is_empty()
            ),
            "WYSIWYG callout must roundtrip into MarkdownBlock::Callout, serialized={serialized:?}, blocks={:?}",
            parsed.blocks
        );
        // Inside the callout body, the cross-node spoiler `||**bold** secret||` must survive unescaped
        if let oarchat_markdown::MarkdownBlock::Callout { blocks, .. } = &parsed.blocks[0]
            && let oarchat_markdown::MarkdownBlock::Paragraph(inlines) = &blocks[0]
        {
            assert!(
                inlines
                    .iter()
                    .any(|n| matches!(n, oarchat_markdown::InlineNode::Spoiler(_))),
                "WYSIWYG spoiler must survive serialization unescaped, got {inlines:?}"
            );
        } else {
            panic!("expected paragraph inside callout");
        }
        // Code block content stays untouched
        assert!(matches!(
            &parsed.blocks[1],
            oarchat_markdown::MarkdownBlock::CodeCard { code, .. } if code.contains("[!NOTE]")
        ));

        // Large-paste stripping handles WYSIWYG paragraph-normalized breaks
        let pasted = "fn a() {}\nfn b() {}";
        assert_eq!(
            crate::composer::strip_pasted_from_draft("fn a() {}\n\nfn b() {}", pasted),
            ""
        );
        assert_eq!(
            crate::composer::strip_pasted_from_draft("```rust\nfn a() {}\nfn b() {}\n```", pasted),
            ""
        );

        // Real WYSIWYG paragraph with pasted multi-param URLs (X, WeChat, Bilibili)
        // must serialize WITHOUT `\&` / `\_` escaping so tails like `&s=46` never split off.
        for raw_url in [
            "https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE&s=46",
            "https://mp.weixin.qq.com/s?__biz=MzA123&mid=2650&idx=1&sn=abc_def&chksm=99",
            "https://www.bilibili.com/video/BV1xx411c7mD/?spm_id_from=333.1007&vd_source=abc_123",
            "Contact alice@oarchat.com or visit www.oarchat.com/docs?a=1&b=2 ",
        ] {
            let p_node = schema
                .node(
                    "paragraph",
                    None,
                    Fragment::from(vec![schema.text(raw_url, vec![])]),
                    vec![],
                )
                .expect("paragraph node");
            let url_doc = schema
                .node("doc", None, Fragment::from(vec![p_node]), vec![])
                .expect("doc node");
            let out = serialize_doc_to_markdown(&url_doc);
            assert_eq!(
                out, raw_url,
                "WYSIWYG serializer must not escape & or _ inside bare URL"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn u3_shift_enter_hard_break_allows_mention_trigger_highlighting_and_replacement() {
        let mk = |name: &str| crate::state::MemberItem {
            id: uuid::Uuid::new_v4(),
            display_name: name.to_string(),
            email: String::new(),
            role: "member".to_string(),
            title: String::new(),
            status_emoji: None,
            status_text: None,
            status_expires_at: None,
            avatar_url: None,
            online: true,
            last_active: String::new(),
            last_active_at: None,
            deactivated: false,
        };
        let idx = crate::state::MentionNameIndex::build(&[mk("Alice")], "Bob");

        // \u{FFFC} (hardBreak) acts as BOTH a valid preceding boundary AND a mention stop
        let spans = find_mention_spans("line1\u{FFFC}@Alice\u{FFFC}@all\u{FFFC}tail", &idx);
        assert_eq!(spans, vec![(6, 12, "member"), (13, 17, "broadcast")]);

        // In a real WYSIWYG paragraph with hardBreak (`Shift+Enter`), `@al` right after
        // hardBreak triggers mention autocomplete, and `@alice` before hardBreak terminates.
        #[component]
        fn U3HardBreakMentionFixture() -> impl IntoElement {
            let h = ComposerRichHandle::new("", false, true);
            let hb = h
                .schema
                .node("hardBreak", None, Fragment::empty(), vec![])
                .expect("hardBreak");
            let p = h
                .schema
                .node(
                    "paragraph",
                    None,
                    Fragment::from(vec![
                        h.schema.text("hello", vec![]),
                        hb.clone(),
                        h.schema.text("@al", vec![]),
                    ]),
                    vec![],
                )
                .expect("paragraph");
            let doc = h
                .schema
                .node("doc", None, Fragment::from(vec![p]), vec![])
                .expect("doc");
            let mut tr = h.session.state().tr();
            tr.replace_with(
                0,
                h.session.state().doc().content().size(),
                doc.content().clone(),
            )
            .expect("replace doc");
            let end_sel = Selection::at_end(tr.doc());
            tr.set_selection(end_sel);
            let _ = h.session.dispatch(tr);
            h.bump_rev();

            let snap = compute_caret_snap(&h.session.state());
            assert_eq!(
                snap.mention_query.as_ref().map(|(_, q)| q.as_str()),
                Some("al"),
                "Shift+Enter hardBreak before @al must trigger active mention query"
            );

            assert!(h.insert_mention_into_session("Alice"));
            let md = h.to_markdown();
            assert!(
                md.contains("hello") && md.contains("@Alice"),
                "replacing @al after Shift+Enter must preserve preceding line and insert @Alice, got: {md:?}"
            );
            assert!(
                !md.contains("hello @Alice"),
                "hardBreak between hello and @Alice must remain intact, got: {md:?}"
            );

            // Typing text after a hardBreak following `@alice` must NOT treat it as an active query
            let p2 = h
                .schema
                .node(
                    "paragraph",
                    None,
                    Fragment::from(vec![
                        h.schema.text("@alice", vec![]),
                        hb,
                        h.schema.text("next", vec![]),
                    ]),
                    vec![],
                )
                .expect("paragraph 2");
            let doc2 = h
                .schema
                .node("doc", None, Fragment::from(vec![p2]), vec![])
                .expect("doc 2");
            let mut tr2 = h.session.state().tr();
            tr2.replace_with(
                0,
                h.session.state().doc().content().size(),
                doc2.content().clone(),
            )
            .expect("replace doc 2");
            let end_sel2 = Selection::at_end(tr2.doc());
            tr2.set_selection(end_sel2);
            let _ = h.session.dispatch(tr2);
            assert_eq!(
                compute_caret_snap(&h.session.state()).mention_query,
                None,
                "hardBreak must terminate preceding @mention query"
            );
            view().child(text("u3-hardbreak-ok"))
        }

        let mut cfg = nsh_engine::EngineConfig::new(nsh_testing::windowed_root::<
            U3HardBreakMentionFixture,
        >());
        cfg.viewport = nsh_core::geometry::Size::new(
            nsh_core::geometry::Points(400.0),
            nsh_core::geometry::Points(200.0),
        );
        let mut app = nsh_testing::Headless::start(cfg).expect("start U3HardBreakMentionFixture");
        app.wait_for("text:u3-hardbreak-ok")
            .expect("U3 Shift+Enter hardBreak mention assertions passed");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn u8_reversed_selection_mention_insertion_replaces_range_and_computes_spacing_from_start() {
        #[component]
        fn U8ReversedSelectionFixture() -> impl IntoElement {
            // Case 1: "hello world" with reversed selection over "world" (anchor=12, head=7)
            let draft = signal("hello world".to_string());
            let h = ComposerRichHandle::new("hello world", false, true);
            {
                let mut tr = h.session.state().tr();
                let rev_sel = TextSelection::create(tr.doc(), 12, Some(7));
                assert_eq!(rev_sel.from(), 7);
                assert_eq!(rev_sel.to(), 12);
                assert_eq!(rev_sel.head(), 7);
                tr.set_selection(rev_sel);
                let _ = h.session.dispatch(tr);
            }
            h.apply_mention_to_draft("Alice", draft);
            assert_eq!(
                draft.get_untracked(),
                "hello @Alice ",
                "reversed selection over 'world' after space must replace it without adding double space"
            );

            // Case 2: "foobar" with reversed selection over "bar" (anchor=7, head=4)
            let draft2 = signal("foobar".to_string());
            let h2 = ComposerRichHandle::new("foobar", false, true);
            {
                let mut tr = h2.session.state().tr();
                let rev_sel = TextSelection::create(tr.doc(), 7, Some(4));
                assert_eq!(rev_sel.from(), 4);
                assert_eq!(rev_sel.to(), 7);
                assert_eq!(rev_sel.head(), 4);
                tr.set_selection(rev_sel);
                let _ = h2.session.dispatch(tr);
            }
            h2.apply_mention_to_draft("Alice", draft2);
            assert_eq!(
                draft2.get_untracked(),
                "foo @Alice ",
                "reversed selection over 'bar' after word char must add leading space from before_from"
            );
            view().child(text("u8-reversed-sel-ok"))
        }

        let mut cfg = nsh_engine::EngineConfig::new(nsh_testing::windowed_root::<
            U8ReversedSelectionFixture,
        >());
        cfg.viewport = nsh_core::geometry::Size::new(
            nsh_core::geometry::Points(400.0),
            nsh_core::geometry::Points(200.0),
        );
        let mut app = nsh_testing::Headless::start(cfg).expect("start U8ReversedSelectionFixture");
        app.wait_for("text:u8-reversed-sel-ok")
            .expect("U8 reversed selection mention assertions passed");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn nsh_0_11_markdown_format_roundtrips_underscore_email_and_inequality_prose() {
        #[component]
        fn EmailRoundTripFixture() -> impl IntoElement {
            // Insert plain text (no link mark) so NSH 0.11 `MarkdownFormat` emits its
            // autolink-separator escapes (`john\_doe\@oarchat.com`, `alice\@oarchat.com`),
            // then verify `to_markdown()` restores the exact plain email addresses.
            let h1 = ComposerRichHandle::new("", false, true);
            {
                let mut tr = h1.session.state().tr();
                tr.insert_text("Mail john_doe@oarchat.com today", None, None);
                let _ = h1.session.dispatch(tr);
            }
            assert_eq!(h1.to_markdown(), "Mail john_doe@oarchat.com today");

            let h2 = ComposerRichHandle::new("", false, true);
            {
                let mut tr = h2.session.state().tr();
                tr.insert_text("if x<y then email alice@oarchat.com and z>0", None, None);
                let _ = h2.session.dispatch(tr);
            }
            assert_eq!(
                h2.to_markdown(),
                r"if x\<y then email alice@oarchat.com and z>0"
            );
            view().child(text("email-rt-ok"))
        }

        let mut cfg =
            nsh_engine::EngineConfig::new(nsh_testing::windowed_root::<EmailRoundTripFixture>());
        cfg.viewport = nsh_core::geometry::Size::new(
            nsh_core::geometry::Points(400.0),
            nsh_core::geometry::Points(200.0),
        );
        let mut app = nsh_testing::Headless::start(cfg).expect("start EmailRoundTripFixture");
        app.wait_for("text:email-rt-ok")
            .expect("NSH 0.11 MarkdownFormat email round-trip assertions passed");
    }
}
