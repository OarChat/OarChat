//! Headless UI and integration tests for the E2EE Notebook feature.

use crate::*;
use nsh_core::geometry::{Points, Size};
use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

#[cfg(test)]
mod cases {
    use super::*;

    #[test]
    fn notebook_e2ee_setup_optional_recovery_skip_single_lock_and_chat_card_security() {
        use nsh_core::prelude::*;
        use oarchat_protocol::notebook::NotebookCardDto;
        use oarchat_ui::{ui_pressable, ui_row};

        const N1_ID: uuid::Uuid = uuid::Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0001);
        const N2_ID: uuid::Uuid = uuid::Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0002);
        const CARD_MSG_KEY: uuid::Uuid =
            uuid::Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0009_0001);

        #[component]
        fn NotebookE2eeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::En);
            store.rail_view.set(RailView::Notebook);
            store.notebook_cards.update(|m| {
                m.insert(
                    CARD_MSG_KEY,
                    NotebookCardDto {
                        note_id: N1_ID,
                        workspace_id: store.active_workspace_id.get_untracked(),
                        scope: "channel".to_string(),
                        key_epoch: 1,
                    },
                );
            });

            // Helper triggers for deterministic headless assertions
            let test_controls = ui_row(2.0)
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .child(
                    ui_pressable("test-nb-trigger-setup", move || {
                        store.notebook.wipe_decrypted_memory(
                            crate::notebook_state::NotebookVaultStage::Setup,
                        );
                        store
                            .notebook
                            .pw_input
                            .set("My-Notebook-Pass-99!".to_string());
                        store
                            .notebook
                            .pw_confirm_input
                            .set("My-Notebook-Pass-99!".to_string());
                        store.notebook.pw_ack.set(true);
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-nb-wrong-single-pw", move || {
                        store
                            .notebook
                            .single_lock_pw_input
                            .set("Wrong-Password-000".to_string());
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-nb-right-single-pw", move || {
                        store
                            .notebook
                            .single_lock_pw_input
                            .set("OarChat-Quiet-Precision-2026".to_string());
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-nb-lock-vault", move || {
                        crate::notebook_api::lock_vault_now(store);
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-nb-trash-n1", move || {
                        crate::notebook_api::move_note_to_trash(store, N1_ID);
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-nb-logout-wipe", move || {
                        store.notebook.reset_for_logout();
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                );

            let probe = text(move || {
            let stage = store.notebook.vault_stage.get();
            let has_rec = store.notebook.has_recovery_code.get();
            let note_cnt = store.notebook.notes.with(Vec::len);
            let n2_unlocked = store
                .notebook
                .find_any_note(N2_ID)
                .is_some_and(|n| !n.is_locked_hidden());
            let t3_done = store.notebook.find_any_note(N1_ID).is_some_and(|n| {
                n.payload.blocks.iter().any(|b| {
                    matches!(
                        b,
                        oarchat_core::NoteBlock::Todo { id, done, .. } if id == "t3" && *done
                    )
                })
            });
            let err_some = store.notebook.single_lock_error.with(Option::is_some);
            let fts_hits = store
                .notebook
                .search_index
                .with(|idx| idx.search("240Hz", 10).len());
            format!(
                "stage={stage:?} rec={has_rec} cnt={note_cnt} n2_unlk={n2_unlocked} t3={t3_done} serr={err_some} fts={fts_hits}"
            )
        })
        .test_id("test-nb-probe")
        .absolute()
        .bottom(px(0.0))
        .left(px(0.0));

            let card_slot =
                view()
                    .w_full()
                    .p(px(6.0))
                    .child(crate::notebook_view::render_notebook_card_el(
                        store,
                        CARD_MSG_KEY,
                        false,
                    ));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
                .child(card_slot)
                .child(crate::panels::active_overlay_layer(store))
                .child(test_controls)
                .child(probe)
        }

        let mut cfg = EngineConfig::new(windowed_root::<NotebookE2eeFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(840.0));
        let mut app = Headless::start(cfg).expect("start NotebookE2eeFixture");

        // 1. Desktop 3-pane Floating Island mounts unlocked with real demo E2EE notes
        app.wait_for("id:notebook-dir-pane")
            .expect("dir pane mounted");
        app.wait_for("id:notebook-list-pane")
            .expect("list pane mounted");
        app.wait_for("id:notebook-editor-pane")
            .expect("editor pane mounted");
        app.wait_for(&format!("id:chat-notebook-card-{N1_ID}"))
            .expect("ID-only chat card mounted");

        // 1b. Home-parity selection contrast (directory pill + note list card + hover preservation)
        app.wait_for("id:nb-scope-all-active-pill")
            .expect("initial active scope must render Home-style elevated ceramic pill");
        assert!(
            app.screen()
                .layout("id:nb-scope-channel-active-pill")
                .unwrap()
                .is_none(),
            "unselected scope must not render active pill"
        );
        let dir_bg = app
            .screen()
            .view_style("id:notebook-dir-pane")
            .unwrap()
            .expect("dir pane style")
            .background_color;
        let active_pill_bg = app
            .screen()
            .view_style("id:nb-scope-all-active-pill")
            .unwrap()
            .expect("active scope pill style")
            .background_color;
        assert_ne!(
            dir_bg, active_pill_bg,
            "directory pane background must contrast clearly with active ceramic pill (dir={dir_bg:?}, pill={active_pill_bg:?})"
        );
        app.press("id:nb-scope-channel")
            .expect("select channel shared scope");
        app.wait_for("id:nb-scope-channel-active-pill")
            .expect("channel scope must mount elevated active pill");
        assert!(
            app.screen()
                .layout("id:nb-scope-all-active-pill")
                .unwrap()
                .is_none(),
            "previous scope pill must unmount on switch"
        );
        let sel_scope_rest = app
            .screen()
            .view_style("id:nb-scope-channel")
            .unwrap()
            .expect("selected scope resting style");
        app.hover("id:nb-scope-channel")
            .expect("hover selected scope row");
        let sel_scope_hov = app
            .screen()
            .view_style("id:nb-scope-channel")
            .unwrap()
            .expect("selected scope hovered style");
        assert_eq!(
            sel_scope_rest.background_color, sel_scope_hov.background_color,
            "hovering selected directory row must not wash out its active pill"
        );
        let unsel_scope_rest = app
            .screen()
            .view_style("id:nb-scope-private")
            .unwrap()
            .expect("unselected scope resting style");
        app.hover("id:nb-scope-private")
            .expect("hover unselected scope row");
        let unsel_scope_hov = app
            .screen()
            .view_style("id:nb-scope-private")
            .unwrap()
            .expect("unselected scope hovered style");
        assert_ne!(
            unsel_scope_rest.background_color, unsel_scope_hov.background_color,
            "hovering unselected directory row must show subtle hover wash"
        );
        app.press("id:nb-scope-all")
            .expect("return to All Notes scope");
        app.wait_for("id:nb-scope-all-active-pill")
            .expect("All Notes pill restored");
        let list_bg = app
            .screen()
            .view_style("id:notebook-list-pane")
            .unwrap()
            .expect("list pane style")
            .background_color;
        let card1_style = app
            .screen()
            .view_style(&format!("id:nb-card-{N1_ID}"))
            .unwrap()
            .expect("selected note card style");
        let card2_style = app
            .screen()
            .view_style(&format!("id:nb-card-{N2_ID}"))
            .unwrap()
            .expect("unselected note card style");
        assert_ne!(
            list_bg, card1_style.background_color,
            "selected ceramic note card must contrast cleanly with warm paper list pane (list={list_bg:?}, sel={:?})",
            card1_style.background_color
        );
        assert_ne!(
            card1_style.background_color, card2_style.background_color,
            "selected note list card must have distinct background from unselected card (sel={:?}, unsel={:?})",
            card1_style.background_color, card2_style.background_color
        );
        app.wait_for(&format!("id:nb-card-active-bar-{N1_ID}"))
            .expect("selected note card must show subtle left Tide Accent indicator");
        assert!(
            app.screen()
                .layout(&format!("id:nb-card-active-bar-{N2_ID}"))
                .unwrap()
                .is_none(),
            "unselected note card must not show active accent bar"
        );

        let init_texts = app.screen().texts();
        assert!(
            init_texts
                .iter()
                .any(|t| t.contains("Quiet Precision v5.0 Walkthrough Notes")),
            "unlocked chat card & editor must display locally decrypted note title"
        );
        assert!(
            init_texts.iter().any(|t| t.contains("fts=1")),
            "in-memory FTS5 index must match unlocked demo note for '240Hz'"
        );

        // 2. Focus mode hides directory & list panes cleanly, then restores them
        app.press("id:nb-ed-focus-btn").expect("enter focus mode");
        assert!(
            app.screen()
                .layout("id:notebook-dir-pane")
                .unwrap()
                .is_none(),
            "focus mode must hide directory pane"
        );
        assert!(
            app.screen()
                .layout("id:notebook-list-pane")
                .unwrap()
                .is_none(),
            "focus mode must hide list pane"
        );
        app.press("id:nb-ed-focus-btn").expect("exit focus mode");
        app.wait_for("id:notebook-dir-pane")
            .expect("dir pane restored after exiting focus mode");

        // 3. Instant Todo toggle updates state in 1 frame
        app.press("id:nb-todo-box-t3").expect("toggle todo t3");
        assert!(
            app.screen().texts().iter().any(|t| t.contains("t3=true")),
            "toggling todo t3 must immediately mark done=true"
        );

        // 4. Single-Note Lock Gate rejects wrong password & accepts real Notebook Password
        app.press(&format!("id:nb-card-{N2_ID}"))
            .expect("select locked note n2");
        app.wait_for("id:nb-single-unlock-pw")
            .expect("single-note lock gate mounted for locked note");
        app.press("id:test-nb-wrong-single-pw")
            .expect("fill wrong pw");
        app.press("id:nb-single-unlock-pw-btn")
            .expect("submit wrong pw");
        app.wait_for("Incorrect Notebook Password. OarChat cannot view or reset it.")
            .expect("wrong password must set error and keep note locked");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("n2_unlk=false") && t.contains("serr=true")),
            "wrong password must keep single-locked note locked"
        );

        app.press("id:test-nb-right-single-pw")
            .expect("fill real demo pw");
        app.press("id:nb-single-unlock-pw-btn")
            .expect("submit real demo pw");
        app.wait_for("id:nb-doc-title-input")
            .expect("correct Notebook Password must unlock single note");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("n2_unlk=true")),
            "single-locked note must be marked unlocked after correct password"
        );

        // 5. Trashing n1 turns ID-only chat card into trashed state (zero plaintext leak!)
        app.press("id:test-nb-trash-n1").expect("move n1 to trash");
        app.wait_for("This encrypted note was moved to Trash")
            .expect("trashed note chat card must show trashed placeholder");

        // 6. Locking vault turns chat card into locked state & wipes decrypted RAM/FTS5
        app.press("id:test-nb-lock-vault").expect("lock vault");
        app.wait_for("id:notebook-unlock-card")
            .expect("vault lock screen mounted");
        app.wait_for("id:notebook-unlock-pw-eye")
            .expect("password visibility eye toggle mounted");
        app.wait_for("id:notebook-forgot-btn")
            .expect("inline forgot password link mounted");
        let unlock_box = app
            .screen()
            .layout("id:notebook-unlock-card")
            .expect("query unlock card")
            .expect("unlock card layout");
        assert!(
            unlock_box.bounds.origin.y.0 >= 140.0,
            "unlock card must be optically vertically centered instead of pinned near topbar (box={unlock_box:?})"
        );
        app.press("id:notebook-unlock-pw-eye")
            .expect("toggle unlock password visibility cleanly");
        // Verify wrong-password error renders INLINE directly below the password input
        // (never above the lock icon/title!)
        app.type_text("id:notebook-unlock-pw", "wrong-vault-password")
            .expect("type wrong vault password");
        app.press("id:notebook-unlock-submit")
            .expect("submit wrong vault password");
        app.wait_for("id:nb-vault-err-banner")
            .expect("inline password error visible");
        let pw_box = app
            .screen()
            .layout("id:notebook-unlock-pw")
            .expect("query pw input")
            .expect("pw input layout");
        let err_box = app
            .screen()
            .layout("id:nb-vault-err-banner")
            .expect("query error row")
            .expect("error row layout");
        assert!(
            err_box.bounds.origin.y.0
                >= pw_box.bounds.origin.y.0 + pw_box.bounds.size.height.0 - 1.0,
            "password error must appear inline BELOW password input, never above lock icon/title (pw={pw_box:?}, err={err_box:?})"
        );
        let locked_texts = app.screen().texts();
        assert!(
            locked_texts
                .iter()
                .any(|t| t.contains("Encrypted Note · Unlock to view title")),
            "locked vault chat card must show locked placeholder, never plaintext title"
        );
        assert!(
            locked_texts
                .iter()
                .any(|t| t.contains("cnt=0") && t.contains("fts=0")),
            "locking vault must wipe decrypted notes and FTS5 RAM index"
        );

        // 7. First-time Vault Setup + Optional Recovery Code Skip ("不强制")
        app.press("id:test-nb-trigger-setup")
            .expect("enter setup stage");
        app.wait_for("id:notebook-setup-submit")
            .expect("setup password submit button visible");
        app.press("id:notebook-setup-submit")
            .expect("submit new vault password");
        app.wait_for("id:notebook-skip-recovery-btn")
            .expect("optional recovery skip button must be shown after setup");
        app.press("id:notebook-skip-recovery-btn")
            .expect("skip optional recovery code");
        app.wait_for("id:notebook-dir-pane").expect(
            "skipping optional recovery code must unlock vault cleanly into 3-pane workspace",
        );
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("stage=Unlocked rec=false")),
            "skipping optional recovery code must keep has_recovery_code=false"
        );

        // 8. Logout wipe clears every decrypted note & FTS5 entry
        app.press("id:test-nb-logout-wipe").expect("logout wipe");
        let wiped = app.screen().texts();
        assert!(
            wiped
                .iter()
                .any(|t| t.contains("cnt=0") && t.contains("fts=0")),
            "logout wipe must zero all decrypted notebook state"
        );
    }

    #[test]
    fn notebook_240hz_zero_remount_editing_popovers_tags_e2ee_lightbox_and_reset() {
        use nsh_core::prelude::*;
        use oarchat_ui::{ui_pressable, ui_row};

        const N1_ID: uuid::Uuid = uuid::Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0001);

        #[component]
        fn Notebook240HzFullFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::En);
            store.rail_view.set(RailView::Notebook);

            let ctrls = ui_row(2.0)
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .child(
                    ui_pressable("test-240-ingest-img", move || {
                        let mut raw_png = Vec::new();
                        {
                            let mut enc = png::Encoder::new(&mut raw_png, 32, 32);
                            enc.set_color(png::ColorType::Rgba);
                            enc.set_depth(png::BitDepth::Eight);
                            enc.write_header()
                                .unwrap()
                                .write_image_data(&vec![180u8; 32 * 32 * 4])
                                .unwrap();
                        }
                        crate::notebook_api::ingest_raw_images_into_note(
                            store,
                            N1_ID,
                            vec![("walkthrough.png".to_string(), raw_png)],
                        );
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-240-open-lb", move || {
                        let imgs: Vec<oarchat_core::NoteImageItem> = store
                            .notebook
                            .find_any_note(N1_ID)
                            .map(|n| {
                                n.payload
                                    .blocks
                                    .iter()
                                    .find_map(|b| match b {
                                        oarchat_core::NoteBlock::Images { items, .. } => {
                                            Some(items.clone())
                                        }
                                        _ => None,
                                    })
                                    .unwrap_or_default()
                            })
                            .unwrap_or_default();
                        crate::notebook_api::open_notebook_image_lightbox(store, &imgs, 0);
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-240-add-tag", move || {
                        crate::notebook_api::add_tag_to_note(store, N1_ID, "240hz-verified");
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-240-drag-enter", move || {
                        store.notebook.drag_hover.set(true);
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-240-lock", move || {
                        crate::notebook_api::lock_vault_now(store);
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                )
                .child(
                    ui_pressable("test-240-confirm-reset", move || {
                        store
                            .overlay
                            .set(Some(ActiveOverlay::ConfirmResetNotebookVault));
                    })
                    .w(px(6.0))
                    .h(px(6.0)),
                );

            let probe = text(move || {
            let nb = store.notebook;
            let srev = nb.struct_rev.get();
            let preset = nb.pending_vault_reset.get();
            let stage = nb.vault_stage.get();
            let (blks, tags_cnt, img_cnt, h1_txt, code_txt) = nb
                .notes
                .with(|all| {
                    all.iter().find(|n| n.id == N1_ID).map(|n| {
                        let h1 = n
                            .payload
                            .blocks
                            .iter()
                            .find_map(|b| match b {
                                oarchat_core::NoteBlock::Heading { id, text, .. }
                                    if id == "h1" =>
                                {
                                    Some(text.clone())
                                }
                                _ => None,
                            })
                            .unwrap_or_default();
                        let cd = n
                            .payload
                            .blocks
                            .iter()
                            .find_map(|b| match b {
                                oarchat_core::NoteBlock::Code { id, code, .. }
                                    if id == "code1" =>
                                {
                                    Some(code.clone())
                                }
                                _ => None,
                            })
                            .unwrap_or_default();
                        (
                            n.payload.blocks.len(),
                            n.payload.tags.len(),
                            n.payload.image_count(),
                            h1,
                            cd,
                        )
                    })
                })
                .unwrap_or_default();
            format!(
                "srev={srev} blks={blks} tags={tags_cnt} imgs={img_cnt} preset={preset} stage={stage:?} h1={h1_txt} cd={code_txt}"
            )
        })
        .test_id("test-240-probe")
        .pointer_events(PointerEvents::None)
        .absolute()
        .bottom(px(0.0))
        .left(px(0.0));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
                .child(crate::panels::active_overlay_layer(store))
                .child(ctrls)
                .child(probe)
        }

        let mut cfg = EngineConfig::new(windowed_root::<Notebook240HzFullFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(840.0));
        let mut app = Headless::start(cfg).expect("start Notebook240HzFullFixture");
        app.wait_for("id:nb-doc-title-input")
            .expect("editor mounted");

        // 1. Verify ALL blocks are editable AND typing causes ZERO structural remounts (`srev=0`)!
        app.wait_for("id:nb-h-h1").expect("heading block editable");
        app.wait_for("id:nb-callout-title-c1")
            .expect("callout block editable");
        app.wait_for("id:nb-code-txt-code1")
            .expect("code block editable");
        app.type_text("id:nb-h-h1", "!")
            .expect("type into heading input");
        app.type_text("id:nb-code-txt-code1", ";")
            .expect("type into code input");
        let after_type = app.screen().texts();
        assert!(
            after_type.iter().any(|t| t.contains("srev=0")),
            "typing into heading & code blocks must NOT increment struct_rev / remount editor (got {after_type:?})"
        );
        assert!(
            after_type
                .iter()
                .any(|t| t.contains("h1=Core Architecture & 240Hz Budget!")),
            "heading edit must persist in note payload"
        );

        // 2. TOC outline popover renders live headings & closes cleanly
        app.press("id:nb-ed-toc-btn").expect("open TOC popover");
        app.wait_for("id:nb-toc-popover")
            .expect("TOC popover mounted");
        app.wait_for("id:nb-toc-item-0")
            .expect("TOC lists first heading");
        app.press("id:nb-toc-close").expect("close TOC popover");
        assert!(app.screen().layout("id:nb-toc-popover").unwrap().is_none());

        // 3. Slash quick-insert popover inserts Divider block cleanly
        app.press("id:nb-ins-slash").expect("open slash popover");
        app.wait_for("id:nb-slash-popover")
            .expect("slash popover mounted");
        app.press("id:nb-slash-divider")
            .expect("insert divider via slash menu");
        assert!(
            app.screen().texts().iter().any(|t| t.contains("blks=9")),
            "inserting divider must increase block count from 8 to 9"
        );

        // 4. Inline Tag add & render
        app.press("id:test-240-add-tag").expect("add inline tag");
        app.wait_for("#240hz-verified")
            .expect("new #240hz-verified tag chip rendered");

        // 5. Share Dialog shows verified E2EE Channel Member Keys list
        app.press("id:nb-ed-share-btn").expect("open Share dialog");
        app.wait_for("id:nb-share-dialog")
            .expect("Share dialog mounted");
        app.wait_for("id:nb-share-members-list")
            .expect("Share dialog must show E2EE channel member keys");
        app.press("id:nb-share-cancel").expect("close Share dialog");

        // 6. Drag-and-drop overlay mounts cleanly on drag enter
        app.press("id:test-240-drag-enter")
            .expect("simulate drag enter");
        app.wait_for("id:notebook-drop-overlay")
            .expect("desktop drop overlay mounted");

        // 7. Encrypted image ingest -> dedicated E2EE Lightbox -> zoom/rotate -> auto-dismiss on vault lock
        app.press("id:test-240-ingest-img")
            .expect("ingest encrypted image");
        app.wait_for("91 words · 1 image")
            .expect("encrypted image inserted into note and live footbar updated");
        assert!(
            app.screen().texts().iter().any(|t| t.contains("imgs=1")),
            "probe must reflect 1 encrypted image in note"
        );
        app.press("id:test-240-open-lb")
            .expect("open dedicated E2EE image lightbox");
        app.wait_for("id:nb-image-lightbox")
            .expect("dedicated E2EE lightbox mounted");
        app.wait_for("id:nb-lb-img-frame")
            .expect("decrypted image rendered in E2EE lightbox");
        app.press("id:nb-lb-zoom-in")
            .expect("zoom in E2EE lightbox");
        app.wait_for("125%")
            .expect("zoom indicator updated to 125%");
        app.press("id:nb-lb-rotate").expect("rotate E2EE lightbox");
        app.wait_for("90°")
            .expect("rotation indicator updated to 90°");

        // Locking vault while E2EE lightbox is open MUST immediately dismiss lightbox!
        app.press("id:test-240-lock")
            .expect("lock vault while lightbox open");
        app.wait_for("id:notebook-unlock-card")
            .expect("vault locked");
        assert!(
            app.screen()
                .layout("id:nb-image-lightbox")
                .unwrap()
                .is_none(),
            "locking vault must immediately close E2EE image lightbox"
        );

        // 8. ConfirmResetNotebookVault sets `pending_vault_reset=true` & transitions to Setup
        app.press("id:test-240-confirm-reset")
            .expect("open confirm reset dialog");
        app.wait_for("id:nb-confirm-reset-vault-confirm")
            .expect("reset confirm button visible");
        app.press("id:nb-confirm-reset-vault-confirm")
            .expect("confirm vault reset");
        app.wait_for("id:notebook-setup-submit")
            .expect("entered Setup stage after vault reset");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("preset=true stage=Setup")),
            "confirming reset must arm pending_vault_reset=true for atomic POST /v1/me/notebook/vault/reset"
        );
    }

    #[test]
    fn notebook_hybrid_live_markdown_source_preview_and_import_md() {
        use nsh_core::prelude::*;
        use oarchat_core::{NoteBlock, NoteImageItem};
        use oarchat_ui::{ui_pressable, ui_row};

        const N1_ID: uuid::Uuid = uuid::Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0001);

        #[component]
        fn NotebookHybridMdFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::En);
            store.rail_view.set(RailView::Notebook);

            let ctrls = ui_row(2.0)
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .child(
                ui_pressable("test-hm-add-blank-p", move || {
                    let nb = store.notebook;
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == N1_ID) {
                            n.payload.blocks.push(NoteBlock::Paragraph {
                                id: format!("live_p_{}", n.payload.blocks.len()),
                                text: String::new(),
                            });
                        }
                    });
                    nb.bump_structure();
                })
                .w(px(6.0))
                .h(px(6.0)),
            )
            .child(
                ui_pressable("test-hm-ingest-img", move || {
                    let mut raw_png = Vec::new();
                    {
                        let mut enc = png::Encoder::new(&mut raw_png, 24, 24);
                        enc.set_color(png::ColorType::Rgba);
                        enc.set_depth(png::BitDepth::Eight);
                        enc.write_header()
                            .unwrap()
                            .write_image_data(&vec![140u8; 24 * 24 * 4])
                            .unwrap();
                    }
                    crate::notebook_api::ingest_raw_images_into_note(
                        store,
                        N1_ID,
                        vec![("diagram.png".to_string(), raw_png)],
                    );
                })
                .w(px(6.0))
                .h(px(6.0)),
            )
            .child(
                ui_pressable("test-hm-cut-paste-img", move || {
                    let original = store.notebook.md_source_draft.get_untracked();
                    let without_img: String = original
                        .lines()
                        .filter(|l| !l.contains("e2ee://"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    // Step A: simulate Cut (`Cmd+X`) of the image line
                    crate::notebook_api::update_markdown_source_text(store, N1_ID, without_img);
                    // Step B: simulate Paste (`Cmd+V`) of the image line back
                    crate::notebook_api::update_markdown_source_text(store, N1_ID, original);
                })
                .w(px(6.0))
                .h(px(6.0)),
            )
            .child(
                ui_pressable("test-hm-drop-md", move || {
                    // Binary NUL file pretending to be .md MUST be ignored;
                    // Valid UTF-8 .md file MUST import into a new encrypted note.
                    crate::notebook_api::handle_notebook_dropped_entries(
                        store,
                        N1_ID,
                        vec![
                            (
                                "evil.md".to_string(),
                                "text/markdown".to_string(),
                                vec![0x89, 0x50, 0x00, 0x47],
                            ),
                            (
                                "dropped-plan.md".to_string(),
                                "text/markdown".to_string(),
                                b"# Dropped Spec\n\n#dropped\n\n- [ ] Verify drop\n".to_vec(),
                            ),
                        ],
                    );
                })
                .w(px(6.0))
                .h(px(6.0)),
            )
            .child(
                ui_pressable("test-hm-import-md", move || {
                    crate::notebook_api::import_markdown_text_as_note(
                        store,
                        "architecture.md",
                        "# Imported Architecture Spec\n\n#markdown #e2ee\n\n## Core Guarantees\n\n- [x] Verified hybrid blocks\n\n```rust\nlet cipher = XChaCha20Poly1305::new(&dek);\n```\n",
                    );
                })
                .w(px(6.0))
                .h(px(6.0)),
            );

            let probe = text(move || {
            let nb = store.notebook;
            let srev = nb.struct_rev.get();
            let mode = nb.editor_mode.get();
            let draft = nb.md_source_draft.get();
            let active_id = nb.active_note_id.get();
            let (title, h_cnt, todo_cnt, callout_cnt, div_cnt, code_cnt, img_cnt, tags_cnt, dek_leak) =
                nb.notes
                    .with(|all| {
                        all.iter()
                            .find(|n| Some(n.id) == active_id)
                            .map(|n| {
                                let mut hc = 0usize;
                                let mut tc = 0usize;
                                let mut cc = 0usize;
                                let mut dc = 0usize;
                                let mut kc = 0usize;
                                let mut leak = false;
                                for b in &n.payload.blocks {
                                    match b {
                                        NoteBlock::Heading { .. } => hc += 1,
                                        NoteBlock::Todo { .. } => tc += 1,
                                        NoteBlock::Callout { .. } => cc += 1,
                                        NoteBlock::Divider { .. } => dc += 1,
                                        NoteBlock::Code { .. } => kc += 1,
                                        NoteBlock::Images { items, .. } => {
                                            for im in items {
                                                let NoteImageItem {
                                                    dek_b64,
                                                    nonce_b64,
                                                    ..
                                                } = im;
                                                if (!dek_b64.is_empty()
                                                    && draft.contains(dek_b64))
                                                    || (!nonce_b64.is_empty()
                                                        && draft.contains(nonce_b64))
                                                {
                                                    leak = true;
                                                }
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                (
                                    n.payload.title.clone(),
                                    hc,
                                    tc,
                                    cc,
                                    dc,
                                    kc,
                                    n.payload.image_count(),
                                    n.payload.tags.len(),
                                    leak,
                                )
                            })
                    })
                    .unwrap_or_default();
            let has_e2ee_ref = draft.contains("e2ee://");
            let _irev = nb.search_index_rev.get();
            let fts_imp = nb
                .search_index
                .with(|idx| idx.search("Guarantees", 10).len());
            format!(
                "hm:srev={srev} mode={mode:?} h={h_cnt} t={todo_cnt} c={callout_cnt} d={div_cnt} k={code_cnt} imgs={img_cnt} tags={tags_cnt} e2ee_ref={has_e2ee_ref} leak={dek_leak} fts_imp={fts_imp} title={title}"
            )
        })
        .test_id("test-hm-probe")
        .pointer_events(PointerEvents::None)
        .absolute()
        .bottom(px(0.0))
        .left(px(0.0));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
                .child(crate::panels::active_overlay_layer(store))
                .child(ctrls)
                .child(probe)
                .child(when(
                    move || {
                        let nb = store.notebook;
                        let _irev = nb.search_index_rev.get();
                        nb.search_index
                            .with(|idx| !idx.search("Guarantees", 10).is_empty())
                    },
                    || {
                        view()
                            .test_id("test-hm-fts-imp")
                            .w(px(2.0))
                            .h(px(2.0))
                            .pointer_events(PointerEvents::None)
                    },
                ))
        }

        let mut cfg = EngineConfig::new(windowed_root::<NotebookHybridMdFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(840.0));
        let mut app = Headless::start(cfg).expect("start NotebookHybridMdFixture");
        app.wait_for("id:nb-editor-mode-switcher")
            .expect("3-mode switcher mounted");

        // 0. Verify Desktop Topbar geometry does NOT overflow even at compact 1024px desktop width
        let bar_box = app
            .screen()
            .layout("id:nb-editor-topbar")
            .expect("query topbar")
            .expect("topbar layout");
        let mode_box = app
            .screen()
            .layout("id:nb-editor-mode-switcher")
            .expect("query switcher")
            .expect("switcher layout");
        let more_box = app
            .screen()
            .layout("id:nb-ed-more-btn")
            .expect("query more btn")
            .expect("more btn layout");
        assert!(
            app.screen().layout("id:rail-pane-close").unwrap().is_none(),
            "desktop Notebook topbar must NOT render top-right close button"
        );
        let share_box = app
            .screen()
            .layout("id:nb-ed-share-btn")
            .expect("query share btn")
            .expect("share btn layout");
        let new_box = app
            .screen()
            .layout("id:notebook-new-note-btn")
            .expect("query new note btn")
            .expect("new note btn layout");
        let search_box = app
            .screen()
            .layout("id:notebook-search-box")
            .expect("query search box")
            .expect("search box layout");
        assert!(
            mode_box.bounds.origin.x.0 >= bar_box.bounds.origin.x.0
                && more_box.bounds.origin.x.0 + more_box.bounds.size.width.0
                    <= bar_box.bounds.origin.x.0 + bar_box.bounds.size.width.0 + 0.5,
            "mode switcher and actions must stay inside topbar bounds (bar={bar_box:?}, mode={mode_box:?}, more={more_box:?})"
        );
        for (lbl, h) in [
            ("search-box", search_box.bounds.size.height.0),
            ("new-note-btn", new_box.bounds.size.height.0),
            ("mode-switcher", mode_box.bounds.size.height.0),
            ("share-btn", share_box.bounds.size.height.0),
            ("more-btn", more_box.bounds.size.height.0),
        ] {
            assert!(
                (h - 30.0).abs() <= 1.0,
                "desktop topbar control {lbl} must follow unified 30px height rhythm (got {h})"
            );
        }
        assert!(
            (new_box.bounds.size.width.0 - 30.0).abs() <= 1.0,
            "desktop compose CTA must stay a compact 30x30 squircle beside search (got w={})",
            new_box.bounds.size.width.0
        );
        app.wait_for("id:nb-dir-e2ee-btn")
            .expect("quiet interactive directory E2EE indicator mounted");
        let foot_box = app
            .screen()
            .layout("id:nb-editor-footbar")
            .expect("query footbar")
            .expect("footbar layout");
        let stats_box = app
            .screen()
            .layout("id:nb-foot-stats")
            .expect("query foot stats")
            .expect("foot stats layout");
        assert!(
            stats_box.bounds.origin.x.0 >= foot_box.bounds.origin.x.0
                && stats_box.bounds.origin.x.0 + stats_box.bounds.size.width.0
                    <= foot_box.bounds.origin.x.0 + foot_box.bounds.size.width.0 + 0.5,
            "footbar status and word stats must never clip off footbar right edge (foot={foot_box:?}, stats={stats_box:?})"
        );

        // 0b. Real-time inline Markdown preview inside Rich Blocks paragraph with ZERO struct_rev remount!
        app.press("id:test-hm-add-blank-p")
            .expect("add blank para for inline preview");
        app.wait_for("id:nb-p-live_p_8").expect("blank para 8");
        let srev_inline_before = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("hm:"))
            .expect("hm probe")
            .split_whitespace()
            .find_map(|tok| tok.strip_prefix("hm:srev="))
            .expect("srev")
            .to_string();
        app.type_text("id:nb-p-live_p_8", "Supports **BoldLive** and `CodeLive`")
            .expect("type inline markdown in paragraph");
        app.wait_for("id:nb-p-live-md-live_p_8")
            .expect("live inline Markdown preview strip must mount under paragraph");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains(&format!("hm:srev={srev_inline_before} "))),
            "live inline Markdown preview must NOT increment struct_rev / remount editor"
        );

        // 1. Live Markdown auto-conversion: `## `, `- [ ] `, `>! `, `--- `
        // Baseline demo note N1 has 8 blocks + 1 inline-preview para = 9 blocks: h=2, t=3, c=1, d=0, k=1.
        app.press("id:test-hm-add-blank-p")
            .expect("add blank para 9");
        app.wait_for("id:nb-p-live_p_9").expect("blank para 9");
        app.type_text("id:nb-p-live_p_9", "## Live Heading")
            .expect("trigger live H2");
        let after_h = app.screen().texts();
        assert!(
            after_h.iter().any(|t| t.contains("h=3")),
            "typing '## ' must auto-convert paragraph to Heading block (got {after_h:?})"
        );

        app.press("id:test-hm-add-blank-p")
            .expect("add blank para 10");
        app.wait_for("id:nb-p-live_p_10").expect("blank para 10");
        app.type_text("id:nb-p-live_p_10", "- [ ] Ship Hybrid Markdown")
            .expect("trigger live Todo");
        let after_t = app.screen().texts();
        assert!(
            after_t.iter().any(|t| t.contains("t=4")),
            "typing '- [ ] ' must auto-convert paragraph to Todo block (got {after_t:?})"
        );

        app.press("id:test-hm-add-blank-p")
            .expect("add blank para 11");
        app.wait_for("id:nb-p-live_p_11").expect("blank para 11");
        app.type_text("id:nb-p-live_p_11", ">! Zero-knowledge")
            .expect("trigger live Callout");
        let after_c = app.screen().texts();
        assert!(
            after_c.iter().any(|t| t.contains("c=2")),
            "typing '>! ' must auto-convert paragraph to Callout block (got {after_c:?})"
        );

        app.press("id:test-hm-add-blank-p")
            .expect("add blank para 12");
        app.wait_for("id:nb-p-live_p_12").expect("blank para 12");
        app.type_text("id:nb-p-live_p_12", "--- ")
            .expect("trigger live Divider");
        let after_d = app.screen().texts();
        assert!(
            after_d.iter().any(|t| t.contains("d=1")),
            "typing '--- ' must auto-convert paragraph to Divider block (got {after_d:?})"
        );

        // 2. Ingest encrypted image -> switch to Markdown Source Mode -> verify safe `e2ee://` ref & zero key leak
        app.press("id:test-hm-ingest-img")
            .expect("ingest encrypted image");
        app.wait_for("95 words · 1 image")
            .expect("encrypted image added to note");
        // Verify canvas stays strictly inside editor pane bounds (no right-edge clipping)
        let pane_box = app
            .screen()
            .layout("id:notebook-editor-pane")
            .expect("query editor pane")
            .expect("editor pane layout");
        let doc_box = app
            .screen()
            .layout("id:nb-doc-canvas")
            .expect("query doc canvas")
            .expect("doc canvas layout");
        assert!(
            doc_box.bounds.origin.x.0 >= pane_box.bounds.origin.x.0 - 0.5
                && doc_box.bounds.origin.x.0 + doc_box.bounds.size.width.0
                    <= pane_box.bounds.origin.x.0 + pane_box.bounds.size.width.0 + 0.5,
            "doc canvas must fit inside editor pane without clipping (pane={pane_box:?}, doc={doc_box:?})"
        );
        // Verify inserting Code / Callout / Quote starts cleanly empty (zero pre-filled fake crypto text!)
        app.press("id:nb-ins-callout")
            .expect("insert empty callout");
        app.press("id:nb-ins-code").expect("insert empty code");
        app.press("id:nb-ins-quote").expect("insert empty quote");
        let after_empty_ins = app.screen().texts();
        assert!(
            !after_empty_ins
                .iter()
                .any(|t| t.contains("XChaCha20Poly1305::new(&dek)")
                    || t.contains("EXIF stripped & XChaCha20 encrypted")),
            "inserted blocks must NOT pre-fill fake crypto text or demo code (got {after_empty_ins:?})"
        );
        // Verify desktop hover feedback on editable block rows & open-canvas click-to-write tail
        let row_rest = app
            .screen()
            .view_style("id:nb-row-p1")
            .expect("query nb-row-p1 resting")
            .expect("nb-row-p1 style");
        app.hover("id:nb-row-p1").expect("hover paragraph row");
        let row_hov = app
            .screen()
            .view_style("id:nb-row-p1")
            .expect("query nb-row-p1 hovered")
            .expect("nb-row-p1 hover style");
        assert_ne!(
            row_rest.background_color, row_hov.background_color,
            "hovering an editable block row on desktop must show subtle hover wash feedback"
        );
        // Clicking the open white canvas below the last block (Quote) appends a trailing paragraph,
        // and clicking it a second time focuses that empty paragraph with ZERO struct_rev remount!
        app.wait_for("id:nb-doc-tail-area")
            .expect("open-canvas tail area mounted");
        app.press("id:nb-doc-tail-area")
            .expect("click open canvas below last block to append paragraph");
        let srev_after_first_tail = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("hm:"))
            .expect("hm probe after first tail click")
            .split_whitespace()
            .find_map(|tok| tok.strip_prefix("hm:srev="))
            .expect("srev")
            .to_string();
        app.press("id:nb-doc-tail-area")
            .expect("click open canvas again when trailing paragraph is already empty");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains(&format!("hm:srev={srev_after_first_tail} "))),
            "clicking open canvas when trailing paragraph is already empty must focus without remounting"
        );
        app.press("id:nb-editor-mode-switcher")
            .expect("open compact editor mode dropdown");
        app.wait_for("id:nb-editor-mode-popover")
            .expect("editor mode popover mounted");
        app.press("id:nb-mode-source")
            .expect("switch to Markdown Source mode");
        app.wait_for("id:nb-md-source-input")
            .expect("Markdown source multiline editor mounted");

        let source_probe = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("hm:"))
            .expect("hm probe visible");
        assert!(
            source_probe.contains("mode=MarkdownSource")
                && source_probe.contains("e2ee_ref=true")
                && source_probe.contains("leak=false"),
            "Markdown source mode must use safe e2ee:// refs and never expose DEK/nonce (got {source_probe})"
        );
        let srev_before = source_probe
            .split_whitespace()
            .find_map(|tok| tok.strip_prefix("hm:srev="))
            .expect("srev token")
            .to_string();

        // 3. 240Hz Zero-Remount in Markdown Source Mode: table insert + typing MUST NOT increment struct_rev!
        app.press("id:nb-md-table")
            .expect("append Markdown table snippet");
        app.type_text("id:nb-md-source-input", "\n\n**Hybrid** `E2EE`")
            .expect("type inline markdown in source mode");
        let after_md_edit = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("hm:"))
            .expect("hm probe after source edit");
        assert!(
            after_md_edit.contains(&format!("hm:srev={srev_before} "))
                && after_md_edit.contains("imgs=1")
                && after_md_edit.contains("leak=false"),
            "editing Markdown source must NOT remount editor (srev unchanged) and must preserve encrypted image (got {after_md_edit})"
        );

        // 3b. Cut & Paste encrypted image line in Markdown Source Mode MUST recover DEK/blob cleanly (zero data loss!)
        app.press("id:test-hm-cut-paste-img")
            .expect("simulate cut and paste of e2ee image line");
        let after_cut_paste = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("hm:"))
            .expect("hm probe after cut/paste");
        assert!(
            after_cut_paste.contains("imgs=1") && after_cut_paste.contains("leak=false"),
            "cutting and pasting e2ee:// image line in Markdown Source must preserve encrypted image DEK & blob (got {after_cut_paste})"
        );

        // 4. Switch to Rich Preview Mode -> verify oarchat-markdown renders table & inline markdown
        app.press("id:nb-editor-mode-switcher")
            .expect("open compact editor mode dropdown for preview");
        app.wait_for("id:nb-editor-mode-popover")
            .expect("editor mode popover mounted for preview");
        app.press("id:nb-mode-preview")
            .expect("switch to Read Preview mode");
        app.wait_for("id:nb-preview-back-edit")
            .expect("Read Preview footbar mounted");
        assert!(
            app.screen()
                .layout("id:nb-md-source-input")
                .unwrap()
                .is_none(),
            "Preview mode must unmount Markdown source editor"
        );
        app.wait_for("Column A")
            .expect("Rich Markdown table header must render in Preview mode");
        app.press("id:nb-preview-back-edit")
            .expect("return to Rich Blocks editing");
        app.wait_for("id:nb-doc-title-input")
            .expect("Rich Blocks title input restored");

        // 5. More Sheet exposes Mode Toggle & Import `.md` action
        app.press("id:nb-ed-more-btn").expect("open More sheet");
        app.wait_for("id:nb-sh-mode-toggle")
            .expect("More sheet exposes mode toggle");
        app.wait_for("id:nb-sh-import-md")
            .expect("More sheet exposes Import Markdown");
        app.press("id:nb-sh-mode-toggle")
            .expect("toggle Markdown source mode via More sheet");
        app.wait_for("id:nb-md-source-input")
            .expect("More sheet mode toggle switches to Markdown source");

        // 6. Import `.md` file into new XChaCha20-Poly1305 encrypted note + local FTS5 index
        app.press("id:test-hm-import-md")
            .expect("import markdown text as new encrypted note");
        app.wait_for("#markdown")
            .expect("imported markdown note tags must render");
        app.wait_for("id:test-hm-fts-imp")
            .expect("background FTS5 indexer must index imported markdown note");
        let imp_probe = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("hm:"))
            .expect("hm probe after import");
        assert!(
            imp_probe.contains("fts_imp=1")
                && imp_probe.contains("mode=RichBlocks")
                && imp_probe.contains("h=1")
                && imp_probe.contains("t=1")
                && imp_probe.contains("k=1")
                && imp_probe.contains("tags=2")
                && imp_probe.contains("title=Imported Architecture Spec"),
            "importing .md must parse title, tags, heading, todo, and fenced code cleanly and index in FTS5 (got {imp_probe})"
        );

        // 7. Drag-and-drop `.md` file imports valid UTF-8 note while rejecting binary NUL masquerading as `.md`
        app.press("id:test-hm-drop-md")
            .expect("simulate dropping binary and valid .md files");
        app.wait_for("#dropped")
            .expect("dropped valid .md file must create encrypted note with parsed #dropped tag");
        let drop_probe = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("hm:"))
            .expect("hm probe after drop");
        assert!(
            drop_probe.contains("title=Dropped Spec") && drop_probe.contains("t=1"),
            "dropped .md must parse title and todo while rejecting binary NUL file (got {drop_probe})"
        );
    }

    #[test]
    fn notebook_enter_slash_backspace_and_caret_focus_parity() {
        use nsh_core::prelude::*;
        use oarchat_core::NoteBlock;

        const N1_ID: uuid::Uuid = uuid::Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0001);

        #[component]
        fn NotebookCaretFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::En);
            store.rail_view.set(RailView::Notebook);
            store.notebook.active_note_id.set(Some(N1_ID));

            let probe = text(move || {
                let nb = store.notebook;
                let active_id = nb.active_note_id.get();
                nb.notes
                    .with(|all| {
                        all.iter().find(|n| Some(n.id) == active_id).map(|n| {
                            let blks: Vec<String> = n
                                .payload
                                .blocks
                                .iter()
                                .map(|b| match b {
                                    NoteBlock::Heading { text, .. } => format!("H({text})"),
                                    NoteBlock::Paragraph { text, .. } => format!("P({text})"),
                                    NoteBlock::Todo { text, .. } => format!("T({text})"),
                                    NoteBlock::Callout { text, .. } => format!("C({text})"),
                                    NoteBlock::Code { code, .. } => format!("K({code})"),
                                    NoteBlock::Quote { text, .. } => format!("Q({text})"),
                                    NoteBlock::Divider { .. } => "D".to_string(),
                                    NoteBlock::Images { .. } => "I".to_string(),
                                    NoteBlock::Unknown(_) => "U".to_string(),
                                })
                                .collect();
                            format!(
                                "caret:title={} tags={} blks={}",
                                n.payload.title,
                                n.payload.tags.join(","),
                                blks.join("|")
                            )
                        })
                    })
                    .unwrap_or_default()
            })
            .test_id("nb-caret-probe")
            .pointer_events(PointerEvents::None)
            .absolute()
            .bottom(px(0.0))
            .left(px(0.0));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
                .child(crate::panels::active_overlay_layer(store))
                .child(probe)
        }

        let mut cfg = EngineConfig::new(windowed_root::<NotebookCaretFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(840.0));
        let mut app = Headless::start(cfg).expect("start NotebookCaretFixture");
        app.wait_for("id:nb-todo-txt-t3")
            .expect("demo todo t3 mounted");

        let read_probe = |app: &Headless| -> String {
            app.screen()
                .texts()
                .into_iter()
                .find(|t| t.starts_with("caret:"))
                .unwrap_or_default()
                .to_string()
        };

        // 1. Todo Enter (non-empty) -> creates new Todo directly below AND moves caret into it
        app.submit("id:nb-todo-txt-t3")
            .expect("press Enter on non-empty todo t3");
        app.press_keys(&["n", "e", "w"])
            .expect("type directly into auto-focused new todo without clicking");
        let after_todo_enter = read_probe(&app);
        assert!(
            after_todo_enter.contains("T(new)"),
            "pressing Enter on a Todo must focus the newly inserted Todo immediately (got {after_todo_enter})"
        );

        // 2. Todo Enter again -> creates empty Todo -> Enter on empty Todo exits checklist to Paragraph with caret inside
        app.press_key("Enter")
            .expect("press Enter on T(new) to create empty todo");
        app.press_key("Enter")
            .expect("press Enter on empty todo to convert to paragraph");
        app.press_keys(&["p", "1"])
            .expect("type directly into converted paragraph without clicking");
        let after_empty_todo_enter = read_probe(&app);
        assert!(
            after_empty_todo_enter.contains("T(new)|P(p1)"),
            "pressing Enter on an empty Todo must convert to a focused Paragraph right below (got {after_empty_todo_enter})"
        );

        // 3. Backspace on empty Heading converts to Paragraph with caret; second Backspace removes it
        app.submit("id:nb-h-h1")
            .expect("press Enter on Heading h1 to insert paragraph directly below");
        app.press_keys(&["h", "b"])
            .expect("type directly into paragraph created below heading");
        let after_h_enter = read_probe(&app);
        assert!(
            after_h_enter.contains("H(Core Architecture & 240Hz Budget)|P(hb)"),
            "pressing Enter on Heading must insert and focus a Paragraph directly below (got {after_h_enter})"
        );

        // 4. Callout title Enter -> focuses Callout body; Code lang Enter -> focuses Code body
        app.submit("id:nb-callout-title-c1")
            .expect("press Enter in callout title");
        app.press_key("z")
            .expect("typing after callout title Enter must go to callout body");
        let after_callout_enter = read_probe(&app);
        assert!(
            after_callout_enter.contains("envelopes.z)"),
            "pressing Enter in Callout title must move caret into Callout body (got {after_callout_enter})"
        );

        app.submit("id:nb-code-lang-code1")
            .expect("press Enter in code language field");
        app.press_key(";")
            .expect("typing after code lang Enter must go to code body");
        let after_code_enter = read_probe(&app);
        assert!(
            after_code_enter.contains("vault_secrets)?;;)"),
            "pressing Enter in Code lang must move caret into Code body (got {after_code_enter})"
        );

        // 5. Title Enter -> focuses first block (zero remount)
        app.submit("id:nb-doc-title-input")
            .expect("press Enter in document title");
        app.press_key("q")
            .expect("typing after Title Enter must go into first block");
        let after_title_enter = read_probe(&app);
        assert!(
            after_title_enter.contains("envelopes.zq)"),
            "pressing Enter in Title must move caret into first focusable block (got {after_title_enter})"
        );

        // 6. Slash `/` menu replaces `/` paragraph in-place (zero stray `/`) AND focuses new Todo
        app.press("id:nb-doc-tail-area")
            .expect("click open canvas tail to create & focus trailing paragraph");
        app.press_key("/")
            .expect("type / in newly focused trailing paragraph to open slash menu");
        app.wait_for("id:nb-slash-todo")
            .expect("slash menu opened on /");
        app.press("id:nb-slash-todo")
            .expect("select Todo from slash menu");
        app.press_keys(&["s", "l"])
            .expect("type directly into slash-inserted todo without clicking");
        let after_slash = read_probe(&app);
        assert!(
            !after_slash.contains("P(/)") && after_slash.contains("T(sl)"),
            "selecting Todo from `/` menu must replace `/` paragraph in-place and focus new Todo (got {after_slash})"
        );

        // 7. Backspace on empty Todo converts to Paragraph with caret inside;
        //    Backspace on empty Paragraph removes it and moves caret to previous block
        app.press_key("Backspace").expect("delete 'l' from T(sl)");
        app.press_key("Backspace").expect("delete 's' from T(s)");
        app.press_key("Backspace")
            .expect("Backspace on empty Todo converts to Paragraph");
        app.press_key("x")
            .expect("typing after empty-Todo Backspace must land in converted Paragraph");
        let after_bs = read_probe(&app);
        assert!(
            after_bs.contains("P(x)"),
            "Backspace on empty Todo must convert to focused Paragraph (got {after_bs})"
        );
        app.press_key("Backspace").expect("delete 'x' from P(x)");
        app.press_key("Backspace")
            .expect("Backspace on empty Paragraph removes it and focuses previous Code block");
        app.press_key("k").expect(
            "typing after removing trailing empty paragraph must land in previous Code block",
        );
        let after_p_bs = read_probe(&app);
        assert!(
            after_p_bs.contains("vault_secrets)?;;k)") && !after_p_bs.contains("|P()"),
            "Backspace on empty Paragraph must remove it and move caret to previous block (got {after_p_bs})"
        );

        // 8. Tag picker button opens popover & Enter adds tag while keeping caret focused for rapid multi-tag entry
        app.press("id:nb-tag-add-btn")
            .expect("open tag picker popover");
        app.wait_for("id:nb-tag-picker-popover")
            .expect("tag picker popover mounted");
        app.type_text("id:nb-tag-add-input", "focus")
            .expect("type first tag");
        app.press_key("Enter").expect("submit first tag");
        app.press_keys(&["o", "k"])
            .expect("type second tag directly without clicking");
        app.press_key("Enter").expect("submit second tag");
        let after_tags = read_probe(&app);
        assert!(
            after_tags.contains("#focus") && after_tags.contains("#ok"),
            "Tag input Enter must keep caret inside tag input across remount (got {after_tags})"
        );
        // Pressing Enter on empty tag input closes the popover cleanly.
        app.press_key("Enter")
            .expect("close tag popover on empty Enter");
        app.wait_for_gone(
            "id:nb-tag-picker-popover",
            std::time::Duration::from_millis(500),
        )
        .expect("tag picker popover closed cleanly");

        // 9. Creating a new blank note focuses the document Title immediately
        app.press("id:notebook-new-note-btn")
            .expect("open new note template dialog");
        app.wait_for("id:nb-tpl-blank")
            .expect("blank template button visible");
        app.press("id:nb-tpl-blank").expect("create blank note");
        app.press_keys(&["m", "y"])
            .expect("type directly into newly created blank note title without clicking");
        let after_new_note = read_probe(&app);
        assert!(
            after_new_note.contains("caret:title=my "),
            "creating a new blank note must focus document Title immediately (got {after_new_note})"
        );

        // 10. Redesigned Security Dialog (Quiet Precision v5.0):
        //     - Calm header without raw hex dump
        //     - Unified Access & Lock grouped rows (expandable password with eye toggles, recovery code; no idle auto-lock timer)
        //     - Collapsed-by-default Encryption & Privacy disclosure with copyable key fingerprint
        //     - Left-anchored Lock button & right-anchored Done button in footer
        app.press("id:nb-dir-security-btn")
            .expect("open Notebook Security dialog");
        app.wait_for("id:nb-security-dialog")
            .expect("security dialog mounted");
        assert!(
            app.screen()
                .layout("id:nb-sec-autolock-segmented")
                .unwrap()
                .is_none(),
            "idle auto-lock timer control must not be rendered"
        );
        assert!(
            app.screen()
                .layout("id:nb-sec-privacy-panel")
                .unwrap()
                .is_none(),
            "privacy & encryption details must be collapsed by default for visual calm"
        );
        // Verify footer leading (Lock) sits to the LEFT of footer trailing (Done) on desktop
        let lock_b = app
            .screen()
            .layout("id:nb-sec-lock-now")
            .unwrap()
            .expect("lock button layout")
            .bounds;
        let done_b = app
            .screen()
            .layout("id:nb-sec-done")
            .unwrap()
            .expect("done button layout")
            .bounds;
        assert!(
            lock_b.origin.x.0 + lock_b.size.width.0 + 40.0 < done_b.origin.x.0,
            "desktop dialog footer must separate Lock on the left from Done on the right (lock={lock_b:?}, done={done_b:?})"
        );
        // Expand Change Password inline form with eye toggles
        app.press("id:nb-sec-toggle-chpw")
            .expect("expand Change Password section");
        app.wait_for("id:nb-sec-chpw-panel")
            .expect("Change Password panel mounted");
        app.wait_for("id:nb-sec-old-pw-eye")
            .expect("Change Password old field must expose eye toggle");
        app.press("id:nb-sec-cancel-pw")
            .expect("collapse Change Password section");
        assert!(
            app.screen()
                .layout("id:nb-sec-chpw-panel")
                .unwrap()
                .is_none(),
            "Cancel must collapse Change Password section cleanly"
        );
        // Generate recovery code inline card
        app.press("id:nb-sec-regen-rec")
            .expect("generate recovery code");
        app.wait_for("id:nb-sec-recovery-card")
            .expect("recovery code card mounted");
        app.wait_for("id:nb-sec-copy-rec")
            .expect("copy recovery code button mounted");
        // Expand Privacy & Encryption disclosure & verify fingerprint copy button
        app.press("id:nb-sec-privacy-toggle")
            .expect("expand privacy details");
        app.wait_for("id:nb-sec-privacy-panel")
            .expect("privacy disclosure panel mounted");
        app.press("id:nb-sec-copy-fp")
            .expect("fingerprint copy button mounted inside disclosure");
        // W5-07: closing with an uncopied recovery code asks for confirmation first;
        // copying it allows Done to close cleanly without confirmation.
        app.press("id:nb-sec-copy-rec")
            .expect("copy generated recovery code");
        app.press("id:nb-sec-done").expect("close security dialog");
        assert!(
            app.screen()
                .layout("id:nb-security-dialog")
                .unwrap()
                .is_none(),
            "Done must close security dialog after recovery code is copied"
        );
    }

    #[test]
    fn notebook_scroll_suppresses_hover_flash_and_preserves_stable_surfaces() {
        use nsh_core::prelude::*;

        #[component]
        fn NotebookScrollStabilityFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::En);
            store.rail_view.set(RailView::Notebook);
            store
                .notebook
                .vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            crate::notebook_api::hydrate_notebook(store);
            // Ensure the active note has enough paragraphs to scroll down and back up.
            if let Some(nid) = store.notebook.active_note_id.get_untracked() {
                store.notebook.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == nid) {
                        for idx in 0..14 {
                            n.payload.blocks.push(oarchat_core::NoteBlock::Paragraph {
                                id: format!("scroll-p-{idx}"),
                                text: format!("Scroll stability line {idx}"),
                            });
                        }
                    }
                });
                store.notebook.bump_structure();
            }

            let bump_save = oarchat_ui::ui_pressable("test-nb-autosave-ack", move || {
                if let Some(nid) = store.notebook.active_note_id.get_untracked() {
                    store.notebook.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == nid) {
                            n.version += 1;
                        }
                    });
                }
            })
            .w(px(8.0))
            .h(px(8.0));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
                .child(bump_save)
        }

        let mut cfg = EngineConfig::new(windowed_root::<NotebookScrollStabilityFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(620.0));
        let mut app = Headless::start(cfg).expect("start NotebookScrollStabilityFixture");
        app.wait_for("id:nb-doc-scroll")
            .expect("document scroll canvas mounted");
        app.wait_for("id:nb-row-p1")
            .expect("first paragraph row mounted");
        app.wait_for("id:nb-tag-add-btn")
            .expect("tag trigger button mounted");

        // 1. Topbar and document scroll canvas must carry opaque surface fills
        // so scrolled blocks never flash through a transparent top seam.
        let topbar_style = app
            .screen()
            .view_style("id:nb-editor-topbar")
            .expect("query topbar style")
            .expect("topbar style present");
        let doc_scroll_style = app
            .screen()
            .view_style("id:nb-doc-scroll")
            .expect("query doc scroll style")
            .expect("doc scroll style present");
        assert_eq!(
            topbar_style.background_color.map(|c| c & 0xff),
            Some(0xff),
            "nb-editor-topbar must be opaque to prevent scroll-under bleed"
        );
        assert_eq!(
            doc_scroll_style.background_color.map(|c| c & 0xff),
            Some(0xff),
            "nb-doc-scroll must carry an opaque surface fill"
        );

        // 2. Idle hover on nb-row-p1 and nb-tag-add-btn activates synchronously.
        let row_rest = app
            .screen()
            .view_style("id:nb-row-p1")
            .unwrap()
            .expect("nb-row-p1 resting");
        let tag_rest = app
            .screen()
            .view_style("id:nb-tag-add-btn")
            .unwrap()
            .expect("nb-tag-add-btn resting");

        app.hover("id:nb-tag-add-btn")
            .expect("hover tag button while idle");
        let tag_hov_idle = app
            .screen()
            .view_style("id:nb-tag-add-btn")
            .unwrap()
            .expect("nb-tag-add-btn hovered");
        assert_ne!(
            tag_rest.background_color, tag_hov_idle.background_color,
            "idle hover on tag trigger button must show subtle hover tint"
        );

        app.hover("id:nb-row-p1")
            .expect("hover paragraph row while idle");
        let row_hov_idle = app
            .screen()
            .view_style("id:nb-row-p1")
            .unwrap()
            .expect("nb-row-p1 hovered");
        assert_ne!(
            row_rest.background_color, row_hov_idle.background_color,
            "idle hover on paragraph row must show hover wash"
        );

        // 3. Scrolling down then back UP must immediately clear active hover AND
        // suppress hover washes on nb-row-p1 and nb-tag-add-btn while scrolling.
        app.scroll("id:nb-doc-scroll", Points(220.0))
            .expect("scroll document down");
        app.scroll("id:nb-doc-scroll", Points(-220.0))
            .expect("scroll document back up");

        let row_after_scroll = app
            .screen()
            .view_style("id:nb-row-p1")
            .unwrap()
            .expect("nb-row-p1 after scroll");
        assert_eq!(
            row_after_scroll.background_color, row_rest.background_color,
            "scrolling must immediately clear active block-row hover wash"
        );

        app.hover("id:nb-row-p1")
            .expect("pointer over nb-row-p1 during active scroll");
        let row_during_scroll = app
            .screen()
            .view_style("id:nb-row-p1")
            .unwrap()
            .expect("nb-row-p1 during scroll");
        assert_eq!(
            row_during_scroll.background_color, row_rest.background_color,
            "hovering a block row mid-scroll must NOT flash hover wash"
        );

        app.hover("id:nb-tag-add-btn")
            .expect("pointer over tag button during active scroll");
        let tag_during_scroll = app
            .screen()
            .view_style("id:nb-tag-add-btn")
            .unwrap()
            .expect("tag button during scroll");
        assert_eq!(
            tag_during_scroll.background_color, tag_rest.background_color,
            "hovering nb-tag-add-btn mid-scroll must NOT flash background"
        );

        // 4. Autosave version ack does not disrupt mounted document or list scroll.
        app.press("id:test-nb-autosave-ack")
            .expect("simulate autosave version ack");
        app.wait_for("id:nb-row-p1")
            .expect("document row remains mounted after autosave ack");
        app.wait_for("id:nb-list-scroll")
            .expect("list scroll remains mounted after autosave ack");
    }

    #[test]
    fn notebook_context_menu_block_selection_and_markdown_actions() {
        use crate::notebook_api;
        use nsh_core::prelude::*;
        use uuid::Uuid;

        // Pure UTF-16 slicing handles ASCII, CJK, surrogate-pair Emoji, and reversed/OOB ranges.
        let sample = "你好🚀Rust";
        let (s, e) = notebook_api::utf16_range_to_byte_range(sample, 2, 4);
        assert_eq!(&sample[s..e], "🚀");
        let (s2, e2) = notebook_api::utf16_range_to_byte_range(sample, 4, 8);
        assert_eq!(&sample[s2..e2], "Rust");
        let (s3, e3) = notebook_api::utf16_range_to_byte_range(sample, 99, 10);
        assert_eq!(&sample[s3..e3], "");

        // Plain-text paste normalization collapses CRLF and single-line breaks cleanly.
        assert_eq!(
            notebook_api::normalize_plain_paste("Line 1\r\n  Line 2 \n", true),
            "Line 1 Line 2"
        );
        assert_eq!(
            notebook_api::normalize_plain_paste("Line 1\r\nLine 2", false),
            "Line 1\nLine 2"
        );

        #[component]
        fn NotebookActionsFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            let nb = store.notebook;
            let nid = nb.active_note_id.get_untracked().expect("active note");

            // Seed deterministic blocks + image block for action verification.
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == nid) {
                    n.payload.blocks = vec![
                        oarchat_core::NoteBlock::Paragraph {
                            id: "blk-a".into(),
                            text: "Alpha XChaCha20 Beta".into(),
                        },
                        oarchat_core::NoteBlock::Todo {
                            id: "blk-b".into(),
                            done: false,
                            text: "Second block".into(),
                        },
                        oarchat_core::NoteBlock::Images {
                            id: "blk-img".into(),
                            layout: "cols-2".into(),
                            items: vec![
                                oarchat_core::NoteImageItem {
                                    id: "im-1".into(),
                                    blob_id: Uuid::new_v4(),
                                    thumb_blob_id: None,
                                    nonce_b64: "n1".into(),
                                    thumb_nonce_b64: None,
                                    dek_b64: "k1".into(),
                                    caption: "arch.png".into(),
                                    width: 800,
                                    height: 600,
                                    size_bytes: 2048,
                                    mime: "image/png".into(),
                                    local_preview_b64: None,
                                    owner_note_id: None,
                                },
                                oarchat_core::NoteImageItem {
                                    id: "im-2".into(),
                                    blob_id: Uuid::new_v4(),
                                    thumb_blob_id: None,
                                    nonce_b64: "n2".into(),
                                    thumb_nonce_b64: None,
                                    dek_b64: "k2".into(),
                                    caption: "mobile.png".into(),
                                    width: 800,
                                    height: 600,
                                    size_bytes: 1024,
                                    mime: "image/png".into(),
                                    local_preview_b64: None,
                                    owner_note_id: None,
                                },
                            ],
                        },
                    ];
                }
            });

            // 1. Inline Markdown formatting (bold wrap + toggle unwrap + code wrap)
            assert!(notebook_api::apply_inline_markdown_format(
                store, nid, "blk-a", 6, 15, "bold"
            ));
            let after_bold = nb
                .find_any_note(nid)
                .unwrap()
                .payload
                .blocks
                .first()
                .and_then(notebook_api::block_plain_text)
                .unwrap();
            assert_eq!(after_bold, "Alpha **XChaCha20** Beta");

            // Toggle bold back off when the **...** range is selected
            assert!(notebook_api::apply_inline_markdown_format(
                store, nid, "blk-a", 6, 19, "bold"
            ));
            let after_unbold = nb
                .find_any_note(nid)
                .unwrap()
                .payload
                .blocks
                .first()
                .and_then(notebook_api::block_plain_text)
                .unwrap();
            assert_eq!(after_unbold, "Alpha XChaCha20 Beta");

            // 2. Splice text into block (replace selection range)
            assert!(notebook_api::splice_text_into_block(
                store, nid, "blk-a", 6, 15, "Argon2id", true
            ));
            let after_paste = nb
                .find_any_note(nid)
                .unwrap()
                .payload
                .blocks
                .first()
                .and_then(notebook_api::block_plain_text)
                .unwrap();
            assert_eq!(after_paste, "Alpha Argon2id Beta");

            // 3. Convert block kind Paragraph -> Heading -> Code -> Paragraph preserving text
            notebook_api::convert_block_kind(store, nid, "blk-a", "h2");
            let h_id = nb.find_any_note(nid).unwrap().payload.blocks[0]
                .id()
                .to_string();
            assert!(matches!(
                &nb.find_any_note(nid).unwrap().payload.blocks[0],
                oarchat_core::NoteBlock::Heading { text, .. } if text == "Alpha Argon2id Beta"
            ));
            notebook_api::convert_block_kind(store, nid, &h_id, "code");
            let c_id = nb.find_any_note(nid).unwrap().payload.blocks[0]
                .id()
                .to_string();
            assert!(matches!(
                &nb.find_any_note(nid).unwrap().payload.blocks[0],
                oarchat_core::NoteBlock::Code { code, .. } if code == "Alpha Argon2id Beta"
            ));

            // 4. Duplicate block + Move block down/up
            notebook_api::duplicate_block(store, nid, &c_id);
            let blocks_after_dup = nb.find_any_note(nid).unwrap().payload.blocks.clone();
            assert_eq!(blocks_after_dup.len(), 4);
            let dup_id = blocks_after_dup[1].id().to_string();
            assert_ne!(dup_id, c_id);

            notebook_api::move_block(store, nid, &dup_id, 1);
            assert_eq!(
                nb.find_any_note(nid).unwrap().payload.blocks[2].id(),
                dup_id.as_str()
            );

            // 5. Cut partial selection removes substring cleanly
            notebook_api::cut_block_or_selection(store, nid, &c_id, 0, 6);
            assert_eq!(
                notebook_api::block_plain_text(&nb.find_any_note(nid).unwrap().payload.blocks[0])
                    .as_deref(),
                Some("Argon2id Beta")
            );

            // 6. Quote selection to active channel composer draft
            store.composer_draft.set(String::new());
            notebook_api::quote_text_to_channel_draft(store, "Line A\nLine B".to_string());
            assert_eq!(store.composer_draft.get_untracked(), "> Line A\n> Line B\n");

            // 7. Toggle image layout & remove single image item
            notebook_api::toggle_image_block_layout(store, nid, "blk-img");
            let img_blk = nb
                .find_any_note(nid)
                .unwrap()
                .payload
                .blocks
                .iter()
                .find(|b| b.id() == "blk-img")
                .cloned()
                .unwrap();
            assert!(matches!(
                img_blk,
                oarchat_core::NoteBlock::Images { ref layout, ref items, .. }
                    if layout == "single" && items.len() == 2
            ));
            notebook_api::remove_image_from_block(store, nid, "blk-img", "im-1");
            let img_blk2 = nb
                .find_any_note(nid)
                .unwrap()
                .payload
                .blocks
                .iter()
                .find(|b| b.id() == "blk-img")
                .cloned()
                .unwrap();
            assert!(matches!(
                img_blk2,
                oarchat_core::NoteBlock::Images { ref items, .. }
                    if items.len() == 1 && items[0].id == "im-2"
            ));

            view().test_id("nb-actions-ok").size_full()
        }

        let cfg = EngineConfig::new(windowed_root::<NotebookActionsFixture>());
        let mut app = Headless::start(cfg).expect("start NotebookActionsFixture");
        app.wait_for("id:nb-actions-ok")
            .expect("all notebook context-menu actions verified");
    }

    #[test]
    fn notebook_desktop_context_menus_all_five_scenarios_and_block_handle() {
        use crate::notebook_state::NotebookContextTarget;
        use nsh_core::prelude::*;
        use uuid::Uuid;

        #[component]
        fn DesktopContextMenuFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::En);
            store.rail_view.set(RailView::Notebook);
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            let nid = nb.active_note_id.get_untracked().expect("active note");
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == nid) {
                    n.payload.blocks.push(oarchat_core::NoteBlock::Paragraph {
                        id: "p-empty".into(),
                        text: String::new(),
                    });
                    n.payload.blocks.push(oarchat_core::NoteBlock::Images {
                        id: "img-blk-1".into(),
                        layout: "cols-2".into(),
                        items: vec![
                            oarchat_core::NoteImageItem {
                                id: "img-item-1".into(),
                                blob_id: Uuid::new_v4(),
                                thumb_blob_id: None,
                                nonce_b64: "n1".into(),
                                thumb_nonce_b64: None,
                                dek_b64: "k1".into(),
                                caption: "architecture-e2ee.png".into(),
                                width: 640,
                                height: 400,
                                size_bytes: 4096,
                                mime: "image/png".into(),
                                local_preview_b64: None,
                                owner_note_id: None,
                            },
                            oarchat_core::NoteImageItem {
                                id: "img-item-2".into(),
                                blob_id: Uuid::new_v4(),
                                thumb_blob_id: None,
                                nonce_b64: "n2".into(),
                                thumb_nonce_b64: None,
                                dek_b64: "k2".into(),
                                caption: "mobile-sheet.png".into(),
                                width: 640,
                                height: 400,
                                size_bytes: 2048,
                                mime: "image/png".into(),
                                local_preview_b64: None,
                                owner_note_id: None,
                            },
                        ],
                    });
                }
            });
            nb.bump_structure();

            let open_block = oarchat_ui::ui_pressable("t-open-block", move || {
                crate::notebook_context_menu::open_block_context_menu(
                    store, nid, "p-empty", 420.0, 260.0, false,
                );
            })
            .w(px(12.0))
            .h(px(12.0));
            let open_sel = oarchat_ui::ui_pressable("t-open-sel", move || {
                nb.open_context_menu(
                    NotebookContextTarget::Block {
                        note_id: nid,
                        block_id: "p1".into(),
                        selection_start: 4,
                        selection_end: 12,
                        selected_text: "Argon2id".into(),
                    },
                    420.0,
                    220.0,
                    false,
                );
            })
            .w(px(12.0))
            .h(px(12.0));
            let open_card = oarchat_ui::ui_pressable("t-open-card", move || {
                nb.open_context_menu(
                    NotebookContextTarget::NoteCard { note_id: nid },
                    260.0,
                    140.0,
                    false,
                );
            })
            .w(px(12.0))
            .h(px(12.0));
            let open_img = oarchat_ui::ui_pressable("t-open-img", move || {
                nb.open_context_menu(
                    NotebookContextTarget::Image {
                        note_id: nid,
                        block_id: "img-blk-1".into(),
                        image_id: "img-item-1".into(),
                        image_index: 0,
                    },
                    500.0,
                    300.0,
                    false,
                );
            })
            .w(px(12.0))
            .h(px(12.0));
            let open_canvas = oarchat_ui::ui_pressable("t-open-canvas", move || {
                nb.open_context_menu(
                    NotebookContextTarget::Canvas { note_id: nid },
                    520.0,
                    420.0,
                    false,
                );
            })
            .w(px(12.0))
            .h(px(12.0));

            view()
                .size_full()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
                .child(
                    oarchat_ui::ui_row(4.0)
                        .h(px(16.0))
                        .child(open_block)
                        .child(open_sel)
                        .child(open_card)
                        .child(open_img)
                        .child(open_canvas),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopContextMenuFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(740.0));
        let mut app = Headless::start(cfg).expect("start DesktopContextMenuFixture");
        app.wait_for("id:nb-blk-handle-p-empty")
            .expect("left 6-dot block handle mounted for desktop paragraph");

        // Scenario 1: Empty Paragraph Block Context Menu (direct fix for raw AppKit English menu)
        app.press("id:t-open-block").expect("open block menu");
        app.wait_for("id:nb-ctx-block-menu")
            .expect("desktop block context menu visible");
        app.wait_for("id:nb-ctx-quick-cut")
            .expect("quick cut button");
        app.wait_for("id:nb-ctx-quick-copy")
            .expect("quick copy button");
        app.wait_for("id:nb-ctx-quick-paste")
            .expect("quick paste button");
        app.wait_for("id:nb-ctx-paste-plain")
            .expect("paste plain row");
        app.wait_for("id:nb-ctx-turn-todo")
            .expect("flat turn-into todo chip");
        app.wait_for("id:nb-ctx-dup-block")
            .expect("duplicate block row");
        app.wait_for("id:nb-ctx-delete-block")
            .expect("isolated danger delete block row");
        // Clicking flat Turn-Into Todo converts in-place and closes menu cleanly
        app.press("id:nb-ctx-turn-todo")
            .expect("convert empty paragraph to todo");
        app.wait_for_gone(
            "id:nb-ctx-block-menu",
            std::time::Duration::from_millis(500),
        )
        .expect("block menu dismissed after conversion");

        // Scenario 2: Selection Right-Click Menu
        app.press("id:t-open-sel").expect("open selection menu");
        app.wait_for("id:nb-ctx-selection-menu")
            .expect("selection menu visible");
        app.wait_for("id:nb-ctx-fmt-bold")
            .expect("inline bold format button");
        app.wait_for("id:nb-ctx-copy-md")
            .expect("copy as markdown row");
        app.wait_for("id:nb-ctx-quote-channel")
            .expect("quote to channel row");
        app.press("id:nb-ctx-fmt-bold")
            .expect("apply bold to selection");
        app.wait_for_gone(
            "id:nb-ctx-selection-menu",
            std::time::Duration::from_millis(500),
        )
        .expect("selection menu dismissed");

        // Scenario 3: Note Card Right-Click Menu
        app.press("id:t-open-card").expect("open card menu");
        app.wait_for("id:nb-ctx-card-menu")
            .expect("note card menu visible");
        app.wait_for("id:nb-ctx-card-pin").expect("pin row");
        app.wait_for("id:nb-ctx-card-share").expect("share row");
        app.wait_for("id:nb-ctx-card-trash")
            .expect("danger move-to-trash row");

        // Scenario 4: Encrypted Image Right-Click Menu
        app.press("id:t-open-img").expect("open image menu");
        app.wait_for("id:nb-ctx-image-menu")
            .expect("image menu visible");
        app.wait_for("id:nb-ctx-img-preview")
            .expect("fullscreen preview row");
        app.wait_for("id:nb-ctx-img-layout")
            .expect("toggle columns row");
        app.wait_for("id:nb-ctx-img-remove")
            .expect("danger remove image row");

        // Scenario 5: Empty Canvas Right-Click Menu
        app.press("id:t-open-canvas").expect("open canvas menu");
        app.wait_for("id:nb-ctx-canvas-menu")
            .expect("canvas menu visible");
        app.wait_for("id:nb-ctx-canvas-paste")
            .expect("paste here row");
        app.wait_for("id:nb-ctx-canvas-lock")
            .expect("lock notebook row");
    }

    #[test]
    fn notebook_mobile_ceramic_sheets_selection_pill_and_obsidian_lightbox_at_320pt() {
        use crate::notebook_state::NotebookMobileSelectionState;
        use nsh_core::prelude::*;
        use uuid::Uuid;

        #[component]
        fn MobileContextFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets {
                    safe_top: 47.0,
                    safe_bottom: 34.0,
                    ..Default::default()
                },
            });
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Notebook);
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            let nid = nb.active_note_id.get_untracked().expect("active note");

            let open_detail_edit = oarchat_ui::ui_pressable("m-open-detail", move || {
                nb.mobile_detail_open.set(true);
                nb.mobile_editing.set(true);
                nb.active_block_id.set(Some("p1".to_string()));
            })
            .w(px(10.0))
            .h(px(10.0));

            let trigger_sel = oarchat_ui::ui_pressable("m-trigger-sel", move || {
                nb.mobile_selection.set(Some(NotebookMobileSelectionState {
                    note_id: nid,
                    block_id: "p1".into(),
                    start: 0,
                    end: 6,
                }));
            })
            .w(px(10.0))
            .h(px(10.0));

            let open_lb = oarchat_ui::ui_pressable("m-open-lb", move || {
                let item = oarchat_core::NoteImageItem {
                    id: "lb-im-1".into(),
                    blob_id: Uuid::new_v4(),
                    thumb_blob_id: None,
                    nonce_b64: "n".into(),
                    thumb_nonce_b64: None,
                    dek_b64: "k".into(),
                    caption: "architecture-e2ee.png".into(),
                    width: 640,
                    height: 400,
                    size_bytes: 245_760,
                    mime: "image/png".into(),
                    local_preview_b64: None,
                    owner_note_id: None,
                };
                crate::notebook_api::open_notebook_image_lightbox(store, &[item], 0);
            })
            .w(px(10.0))
            .h(px(10.0));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
                .child(
                    oarchat_ui::ui_row(4.0)
                        .h(px(14.0))
                        .child(open_detail_edit)
                        .child(trigger_sel)
                        .child(open_lb),
                )
                .child(crate::panels::active_overlay_layer(store))
        }

        // Verify extreme 320pt narrow mobile viewport (zero overflow + >= 44pt targets)
        let mut cfg = EngineConfig::new(windowed_root::<MobileContextFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut app = Headless::start(cfg).expect("start MobileContextFixture");

        // 1. Mobile Note Card long-press opens Ceramic Note Card Bottom Sheet
        let card_sel = "id:nb-card-00000000-0000-4000-8000-000000010001";
        app.wait_for(card_sel).expect("mobile note card mounted");
        app.long_press(card_sel)
            .expect("long-press mobile note card");
        app.wait_for("id:nb-m-card-sheet")
            .expect("mobile Ceramic note card sheet opened");
        app.wait_for("id:nb-m-card-pin")
            .expect("card sheet pin tile");
        app.wait_for("id:nb-m-card-trash")
            .expect("card sheet isolated danger trash row");
        app.press("id:nb-m-card-sheet-close")
            .expect("close mobile card sheet");
        app.wait_for_gone("id:nb-m-card-sheet", std::time::Duration::from_millis(500))
            .expect("mobile card sheet dismissed");

        // 2. Mobile Detail Edit: active block shows >= 44pt '⋯' button -> opens Ceramic Block Sheet
        app.press("id:m-open-detail")
            .expect("enter mobile detail edit mode");
        app.wait_for("id:nb-blk-more-p1")
            .expect("active mobile block ⋯ button mounted");
        let more_bounds = app
            .screen()
            .layout("id:nb-blk-more-p1")
            .expect("query more btn layout")
            .expect("more btn layout present")
            .bounds;
        assert!(
            more_bounds.size.width.0 >= 44.0 && more_bounds.size.height.0 >= 44.0,
            "mobile block ⋯ button must meet >= 44pt touch target, got {}x{}",
            more_bounds.size.width.0,
            more_bounds.size.height.0
        );
        app.press("id:nb-blk-more-p1")
            .expect("tap active mobile block ⋯ button");
        app.wait_for("id:nb-m-block-sheet")
            .expect("mobile Ceramic block bottom sheet opened");
        app.wait_for("id:nb-m-blk-copy").expect("block copy tile");
        app.wait_for("id:nb-ctx-turn-code")
            .expect("flat 3x2 turn-into code chip visible at 320pt");
        let sheet_bounds = app
            .screen()
            .layout("id:nb-m-block-sheet")
            .unwrap()
            .expect("block sheet layout")
            .bounds;
        assert!(
            sheet_bounds.origin.x.0 >= -0.5
                && sheet_bounds.origin.x.0 + sheet_bounds.size.width.0 <= 320.5,
            "mobile block sheet must fit within 320pt width"
        );
        app.press("id:nb-m-block-sheet-close")
            .expect("close mobile block sheet");
        app.wait_for_gone("id:nb-m-block-sheet", std::time::Duration::from_millis(500))
            .expect("mobile block sheet dismissed");

        // 3. Mobile Floating Selection Pill fits inside 320pt with zero clipping
        app.press("id:m-trigger-sel")
            .expect("simulate mobile text selection");
        app.wait_for("id:nb-m-selection-pill")
            .expect("mobile floating selection pill mounted");
        let pill_bounds = app
            .screen()
            .layout("id:nb-m-selection-pill")
            .unwrap()
            .expect("selection pill layout")
            .bounds;
        assert!(
            pill_bounds.origin.x.0 >= 0.0
                && pill_bounds.origin.x.0 + pill_bounds.size.width.0 <= 320.5,
            "selection pill must fit cleanly inside 320pt width, got x={} w={}",
            pill_bounds.origin.x.0,
            pill_bounds.size.width.0
        );
        app.press("id:nb-m-sel-bold")
            .expect("tap bold on mobile selection pill");
        app.wait_for_gone(
            "id:nb-m-selection-pill",
            std::time::Duration::from_millis(500),
        )
        .expect("selection pill dismissed after formatting");

        // 4. Full-Screen Encrypted Image Lightbox opens Obsidian Dark Frosted Sheet
        app.press("id:m-open-lb")
            .expect("open encrypted image lightbox");
        app.wait_for("id:nb-lb-more")
            .expect("lightbox more button mounted");
        app.press("id:nb-lb-more")
            .expect("tap lightbox more button");
        app.wait_for("id:nb-lb-obsidian-sheet")
            .expect("Obsidian dark frosted bottom sheet opened in lightbox");
        app.wait_for("id:nb-lb-sh-save")
            .expect("save to photos action visible");
    }

    #[test]
    fn notebook_desktop_block_drag_reorder_drop_line_and_handle_click() {
        use nsh_core::geometry::{Points, Size, point};
        use nsh_core::prelude::*;
        use nsh_testing::DragOptions;
        use std::sync::{Arc, Mutex};
        use uuid::Uuid;

        let shared_order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let order_slot = Arc::clone(&shared_order);
        let note_id = Uuid::parse_str("00000000-0000-4000-8000-000000020001").unwrap();

        type OrderSlot = std::sync::OnceLock<Mutex<Option<Arc<Mutex<Vec<String>>>>>>;
        static CAPTURE_ORDER: OrderSlot = std::sync::OnceLock::new();
        *CAPTURE_ORDER
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(order_slot);

        #[component]
        fn DesktopDragFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.rail_view.set(RailView::Notebook);
            let note_id = Uuid::parse_str("00000000-0000-4000-8000-000000020001").unwrap();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: note_id,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "Block Drag Reorder Note".into(),
                        tags: vec![],
                        blocks: vec![
                            oarchat_core::NoteBlock::Heading {
                                id: "b0".into(),
                                level: 2,
                                text: "First Block".into(),
                            },
                            oarchat_core::NoteBlock::Paragraph {
                                id: "b1".into(),
                                text: "Second Block".into(),
                            },
                            oarchat_core::NoteBlock::Todo {
                                id: "b2".into(),
                                done: false,
                                text: "Third Block".into(),
                            },
                            oarchat_core::NoteBlock::Paragraph {
                                id: "b3".into(),
                                text: "Fourth Block".into(),
                            },
                        ],
                    },
                    dek: None,
                }]);
            nb.active_note_id.set(Some(note_id));

            // Unit verification of exact slot semantics (including no-op guards)
            // on a scratch note while mounted in NSH reactive context.
            let scratch_id = Uuid::parse_str("00000000-0000-4000-8000-000000020099").unwrap();
            nb.notes.update(|all| {
                let mut n = all[0].clone();
                n.id = scratch_id;
                all.push(n);
            });
            assert!(!crate::notebook_api::move_block_to_slot(
                store, scratch_id, "b1", 1
            ));
            assert!(!crate::notebook_api::move_block_to_slot(
                store, scratch_id, "b1", 2
            ));
            assert!(crate::notebook_api::move_block_to_slot(
                store, scratch_id, "b0", 3
            ));
            let after_down: Vec<String> = nb
                .find_any_note(scratch_id)
                .unwrap()
                .payload
                .blocks
                .iter()
                .map(|b| b.id().to_string())
                .collect();
            assert_eq!(after_down, vec!["b1", "b2", "b0", "b3"]);
            assert!(crate::notebook_api::move_block_to_slot(
                store, scratch_id, "b3", 0
            ));
            let after_up: Vec<String> = nb
                .find_any_note(scratch_id)
                .unwrap()
                .payload
                .blocks
                .iter()
                .map(|b| b.id().to_string())
                .collect();
            assert_eq!(after_up, vec!["b3", "b1", "b2", "b0"]);
            nb.notes.update(|all| all.retain(|n| n.id != scratch_id));

            let mut rects = std::collections::HashMap::new();
            rects.insert("b0".to_string(), (0.0, 54.0));
            rects.insert("b1".to_string(), (62.0, 54.0));
            rects.insert("b2".to_string(), (124.0, 54.0));
            let ids = vec!["b0".to_string(), "b1".to_string(), "b2".to_string()];
            assert_eq!(
                crate::notebook_api::compute_mobile_reorder_slot(&ids, &rects, 10.0),
                0
            );
            assert_eq!(
                crate::notebook_api::compute_mobile_reorder_slot(&ids, &rects, 80.0),
                1
            );
            assert_eq!(
                crate::notebook_api::compute_mobile_reorder_slot(&ids, &rects, 180.0),
                3
            );

            // Mirror live block order to shared_order for headless assertions.
            effect(move || {
                let ids: Vec<String> = nb.notes.with(|all| {
                    all.iter()
                        .find(|n| n.id == note_id)
                        .map(|n| {
                            n.payload
                                .blocks
                                .iter()
                                .map(|b| b.id().to_string())
                                .collect()
                        })
                        .unwrap_or_default()
                });
                if let Some(arc) = CAPTURE_ORDER.get().and_then(|m| m.lock().unwrap().clone()) {
                    *arc.lock().unwrap() = ids;
                }
            });

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopDragFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(740.0));
        let mut app = Headless::start(cfg).expect("start DesktopDragFixture");
        let _ = note_id;

        app.wait_for("id:nb-blk-handle-b0")
            .expect("b0 handle mounted");
        app.wait_for("id:nb-row-b2").expect("b2 row mounted");

        let h0 = app
            .screen()
            .layout("id:nb-blk-handle-b0")
            .unwrap()
            .expect("b0 handle layout")
            .bounds;
        let r2 = app
            .screen()
            .layout("id:nb-row-b2")
            .unwrap()
            .expect("b2 row layout")
            .bounds;

        // Drag b0's 6-dot handle onto the lower half of b2 and hold to inspect drop line + dim.
        let h0_cx = h0.origin.x.0 + h0.size.width.0 * 0.5;
        let h0_cy = h0.origin.y.0 + h0.size.height.0 * 0.5;
        let target_x = r2.origin.x.0 + r2.size.width.0 * 0.5;
        let target_y = r2.origin.y.0 + r2.size.height.0 * 0.80;
        app.drag_and_hold(
            "id:nb-blk-handle-b0",
            point(Points(target_x - h0_cx), Points(target_y - h0_cy)),
            DragOptions::default(),
        )
        .expect("drag_and_hold b0 onto lower half of b2");

        let bot_line_style = app
            .screen()
            .view_style("id:nb-drop-after-b2")
            .unwrap()
            .expect("b2 bottom drop line style");
        assert!(
            (bot_line_style.opacity - 1.0).abs() < 0.01,
            "expected b2 bottom insertion line visible mid-drag, got opacity {}",
            bot_line_style.opacity
        );
        let src_row_style = app
            .screen()
            .view_style("id:nb-row-b0")
            .unwrap()
            .expect("b0 row style");
        assert!(
            src_row_style.opacity < 0.5,
            "expected dragged source block b0 dimmed mid-drag, got opacity {}",
            src_row_style.opacity
        );

        app.drop_held().expect("drop b0 after b2");
        assert_eq!(
            *shared_order.lock().unwrap(),
            vec!["b1", "b2", "b0", "b3"],
            "dragging b0 onto lower half of b2 must reorder blocks to [b1, b2, b0, b3]"
        );

        // Drag b3 upward onto upper half of b1 (moves b3 to index 0).
        let h3 = app
            .screen()
            .layout("id:nb-blk-handle-b3")
            .unwrap()
            .expect("b3 handle layout")
            .bounds;
        let r1 = app
            .screen()
            .layout("id:nb-row-b1")
            .unwrap()
            .expect("b1 row layout")
            .bounds;
        let dy_up =
            (r1.origin.y.0 + r1.size.height.0 * 0.15) - (h3.origin.y.0 + h3.size.height.0 * 0.5);
        let dx_up =
            (r1.origin.x.0 + r1.size.width.0 * 0.5) - (h3.origin.x.0 + h3.size.width.0 * 0.5);
        app.drag(
            "id:nb-blk-handle-b3",
            point(Points(dx_up), Points(dy_up)),
            DragOptions::default(),
        )
        .expect("drag b3 to top half of b1");
        assert_eq!(
            *shared_order.lock().unwrap(),
            vec!["b3", "b1", "b2", "b0"],
            "dragging b3 onto top half of b1 must move b3 to first slot"
        );

        // Short click (< 4pt) on handle must STILL open the Block Context Menu.
        app.press("id:nb-blk-handle-b1")
            .expect("click b1 handle opens context menu");
        app.wait_for("id:nb-ctx-block-menu")
            .expect("block context menu still opens on handle click");
    }

    #[test]
    fn notebook_mobile_reorder_mode_instant_drag_and_320pt_layout() {
        use nsh_core::geometry::{Points, Size, point};
        use nsh_core::prelude::*;
        use nsh_testing::DragOptions;
        use std::sync::{Arc, Mutex};
        use uuid::Uuid;

        let shared_order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        type OrderSlot = std::sync::OnceLock<Mutex<Option<Arc<Mutex<Vec<String>>>>>>;
        static MOBILE_CAPTURE_ORDER: OrderSlot = std::sync::OnceLock::new();
        *MOBILE_CAPTURE_ORDER
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(Arc::clone(&shared_order));

        #[component]
        fn MobileReorderFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.rail_view.set(RailView::Notebook);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let note_id = Uuid::parse_str("00000000-0000-4000-8000-000000020002").unwrap();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: note_id,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "Mobile Touch Reorder".into(),
                        tags: vec![],
                        blocks: vec![
                            oarchat_core::NoteBlock::Heading {
                                id: "m0".into(),
                                level: 2,
                                text: "Alpha Block".into(),
                            },
                            oarchat_core::NoteBlock::Paragraph {
                                id: "m1".into(),
                                text: "Beta Block".into(),
                            },
                            oarchat_core::NoteBlock::Todo {
                                id: "m2".into(),
                                done: false,
                                text: "Gamma Block".into(),
                            },
                        ],
                    },
                    dek: None,
                }]);
            nb.active_note_id.set(Some(note_id));
            nb.mobile_detail_open.set(true);
            nb.mobile_editing.set(true);

            effect(move || {
                let ids: Vec<String> = nb.notes.with(|all| {
                    all.iter()
                        .find(|n| n.id == note_id)
                        .map(|n| {
                            n.payload
                                .blocks
                                .iter()
                                .map(|b| b.id().to_string())
                                .collect()
                        })
                        .unwrap_or_default()
                });
                if let Some(arc) = MOBILE_CAPTURE_ORDER
                    .get()
                    .and_then(|m| m.lock().unwrap().clone())
                {
                    *arc.lock().unwrap() = ids;
                }
            });

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<MobileReorderFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut app = Headless::start(cfg).expect("start MobileReorderFixture");

        app.wait_for("id:nb-m-reorder-btn")
            .expect("mobile edit toolbar reorder button mounted");
        app.press("id:nb-m-reorder-btn")
            .expect("enter dedicated mobile reorder mode");
        app.wait_for("id:nb-m-reorder-list")
            .expect("mobile reorder list mounted");
        app.wait_for("id:nb-m-reorder-done")
            .expect("single primary Done CTA mounted in mobile reorder header");

        let h0 = app
            .screen()
            .layout("id:nb-m-reorder-handle-m0")
            .unwrap()
            .expect("m0 handle layout")
            .bounds;
        assert!(
            h0.size.width.0 >= 44.0 && h0.size.height.0 >= 44.0,
            "mobile reorder handle must be >= 44x44pt, got {}x{}",
            h0.size.width.0,
            h0.size.height.0
        );
        assert!(
            h0.origin.x.0 + h0.size.width.0 <= 320.5,
            "mobile reorder handle must fit within 320pt width"
        );

        let r2 = app
            .screen()
            .layout("id:nb-m-reorder-row-m2")
            .unwrap()
            .expect("m2 row layout")
            .bounds;
        // Drag m0's instant-drag handle down past m2's bottom to move m0 to the end.
        let dy =
            (r2.origin.y.0 + r2.size.height.0 + 12.0) - (h0.origin.y.0 + h0.size.height.0 * 0.5);
        app.drag(
            "id:nb-m-reorder-handle-m0",
            point(Points(0.0), Points(dy)),
            DragOptions::default(),
        )
        .expect("instant touch drag m0 handle past m2");
        assert_eq!(
            *shared_order.lock().unwrap(),
            vec!["m1", "m2", "m0"],
            "mobile instant handle drag must reorder blocks to [m1, m2, m0]"
        );

        app.press("id:nb-m-reorder-done")
            .expect("tap Done to return to mobile detail editor");
        app.wait_for_gone(
            "id:nb-m-reorder-list",
            std::time::Duration::from_millis(500),
        )
        .expect("mobile reorder list dismissed cleanly");
        app.wait_for("id:nb-m-reorder-btn")
            .expect("returned to mobile detail edit mode");
    }

    #[test]
    fn notebook_tags_desktop_popover_auto_commit_and_mobile_ceramic_sheet() {
        use nsh_core::geometry::{Points, Size};
        use nsh_core::prelude::*;
        use std::sync::{Arc, Mutex};
        use uuid::Uuid;

        #[derive(Default)]
        struct TagSnap {
            tags: Vec<String>,
            filter: Option<String>,
            draft: String,
        }
        type SnapSlot = std::sync::OnceLock<Mutex<Option<Arc<Mutex<TagSnap>>>>>;

        // ---- Part 1: Desktop Anchored Tag Picker, Auto-Commit & Filter Hygiene ----
        let d_snap = Arc::new(Mutex::new(TagSnap::default()));
        static DESKTOP_TAG_SNAP: SnapSlot = std::sync::OnceLock::new();
        *DESKTOP_TAG_SNAP
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(Arc::clone(&d_snap));

        #[component]
        fn DesktopTagFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.rail_view.set(RailView::Notebook);
            let n1 = Uuid::parse_str("00000000-0000-4000-8000-000000030001").unwrap();
            let n2 = Uuid::parse_str("00000000-0000-4000-8000-000000030002").unwrap();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes.set(vec![
                crate::notebook_state::DecryptedNotebookNote {
                    id: n1,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "测试".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "p1".into(),
                            text: "Body".into(),
                        }],
                    },
                    dek: None,
                },
                crate::notebook_state::DecryptedNotebookNote {
                    id: n2,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "参考笔记".into(),
                        tags: vec!["#设计".into(), "#架构".into()],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "p2".into(),
                            text: "Sibling".into(),
                        }],
                    },
                    dek: None,
                },
            ]);
            nb.active_note_id.set(Some(n1));

            effect(move || {
                let tags = nb.notes.with(|all| {
                    all.iter()
                        .find(|n| n.id == n1)
                        .map(|n| n.payload.tags.clone())
                        .unwrap_or_default()
                });
                let filter = nb.tag_filter.get();
                let draft = nb.tag_draft_input.get();
                if let Some(arc) = DESKTOP_TAG_SNAP
                    .get()
                    .and_then(|m| m.lock().unwrap().clone())
                {
                    let mut s = arc.lock().unwrap();
                    s.tags = tags;
                    s.filter = filter;
                    s.draft = draft;
                }
            });

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopTagFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(740.0));
        let mut app = Headless::start(cfg).expect("start DesktopTagFixture");

        // Resting meta row shows calm trigger button (NO always-open input pill).
        app.wait_for("id:nb-meta-tags-row")
            .expect("meta tags row mounted");
        app.wait_for("id:nb-tag-add-btn")
            .expect("tag add trigger button mounted");
        assert!(
            app.screen()
                .layout("id:nb-tag-add-input")
                .unwrap()
                .is_none(),
            "resting tag row must NOT mount an always-open input box"
        );

        // Open anchored popover -> verify existing workspace suggestions appear.
        app.press("id:nb-tag-add-btn")
            .expect("open desktop tag picker popover");
        app.wait_for("id:nb-tag-picker-popover")
            .expect("desktop tag picker popover visible");
        app.wait_for("id:nb-tag-opt-0")
            .expect("existing sibling tag suggestion listed");

        // Type CJK tag and click outside -> must auto-commit cleanly (never stay stranded in input).
        app.type_text("id:nb-tag-add-input", "大叔大婶")
            .expect("type CJK tag draft");
        app.wait_for("id:nb-tag-create-row")
            .expect("create tag action row shown");
        app.press("id:nb-doc-tail-area")
            .expect("click outside popover to auto-commit draft");
        app.wait_for_gone(
            "id:nb-tag-picker-popover",
            std::time::Duration::from_millis(500),
        )
        .expect("popover dismissed on outside click");
        {
            let s = d_snap.lock().unwrap();
            assert_eq!(
                s.tags,
                vec!["#大叔大婶"],
                "outside click must auto-commit non-empty tag draft"
            );
            assert!(s.draft.is_empty(), "tag draft must be cleared after commit");
        }

        // Re-open popover -> 1-click attach existing suggestion + Escape discards stray draft.
        app.press("id:nb-tag-add-btn").expect("re-open tag picker");
        app.wait_for("id:nb-tag-opt-0").expect("suggestion visible");
        app.press("id:nb-tag-opt-0")
            .expect("1-click attach existing suggestion");
        assert_eq!(
            d_snap.lock().unwrap().tags.len(),
            2,
            "1-click suggestion must attach tag"
        );
        app.type_text("id:nb-tag-add-input", "cancelme")
            .expect("type draft to discard");
        app.press_key("Escape").expect("Escape discards draft");
        app.wait_for_gone(
            "id:nb-tag-picker-popover",
            std::time::Duration::from_millis(500),
        )
        .expect("Escape closes popover");
        assert!(
            !d_snap
                .lock()
                .unwrap()
                .tags
                .iter()
                .any(|t| t.contains("cancelme")),
            "Escape must discard uncommitted draft without creating tag"
        );

        // Clicking tag label toggles tag filter; clicking × removes tag without triggering filter.
        app.press("id:nb-note-tag-0")
            .expect("click tag chip toggles filter");
        assert_eq!(
            d_snap.lock().unwrap().filter.as_deref(),
            Some("#大叔大婶"),
            "clicking tag chip must toggle sidebar tag filter"
        );
        app.press("id:nb-note-tag-0")
            .expect("second click clears filter");
        assert!(d_snap.lock().unwrap().filter.is_none());

        app.press("id:nb-note-tag-rm-0")
            .expect("remove first tag via × button");
        assert_eq!(
            d_snap.lock().unwrap().tags.len(),
            1,
            "× button must remove tag"
        );
        assert!(
            d_snap.lock().unwrap().filter.is_none(),
            "clicking × remove button must NOT activate tag filter"
        );

        // ---- Part 2: Mobile 320pt Ceramic Tag Management Bottom Sheet ----
        let m_snap = Arc::new(Mutex::new(TagSnap::default()));
        static MOBILE_TAG_SNAP: SnapSlot = std::sync::OnceLock::new();
        *MOBILE_TAG_SNAP
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(Arc::clone(&m_snap));

        #[component]
        fn MobileTagFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.rail_view.set(RailView::Notebook);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let n1 = Uuid::parse_str("00000000-0000-4000-8000-000000030011").unwrap();
            let n2 = Uuid::parse_str("00000000-0000-4000-8000-000000030012").unwrap();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes.set(vec![
                crate::notebook_state::DecryptedNotebookNote {
                    id: n1,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "移动端标签".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "mp1".into(),
                            text: "Mobile body".into(),
                        }],
                    },
                    dek: None,
                },
                crate::notebook_state::DecryptedNotebookNote {
                    id: n2,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "参考".into(),
                        tags: vec!["#待办".into()],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "mp2".into(),
                            text: "Ref".into(),
                        }],
                    },
                    dek: None,
                },
            ]);
            nb.active_note_id.set(Some(n1));
            nb.mobile_detail_open.set(true);
            nb.mobile_editing.set(true);

            effect(move || {
                let tags = nb.notes.with(|all| {
                    all.iter()
                        .find(|n| n.id == n1)
                        .map(|n| n.payload.tags.clone())
                        .unwrap_or_default()
                });
                if let Some(arc) = MOBILE_TAG_SNAP
                    .get()
                    .and_then(|m| m.lock().unwrap().clone())
                {
                    arc.lock().unwrap().tags = tags;
                }
            });

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileTagFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileTagFixture");

        mapp.wait_for("id:nb-m-tag-btn")
            .expect("mobile toolbar tag button mounted");
        let tb_btn = mapp
            .screen()
            .layout("id:nb-m-tag-btn")
            .unwrap()
            .expect("mobile tag btn layout")
            .bounds;
        assert!(
            tb_btn.size.height.0 >= 44.0,
            "mobile toolbar tag button must be >= 44pt tall, got {}",
            tb_btn.size.height.0
        );

        mapp.press("id:nb-m-tag-btn")
            .expect("open mobile Ceramic tag sheet");
        mapp.wait_for("id:nb-m-tag-sheet")
            .expect("mobile Ceramic tag sheet opened");
        let sheet_b = mapp
            .screen()
            .layout("id:nb-m-tag-sheet")
            .unwrap()
            .expect("mobile tag sheet bounds")
            .bounds;
        assert!(
            sheet_b.origin.x.0 >= -0.5 && sheet_b.origin.x.0 + sheet_b.size.width.0 <= 320.5,
            "mobile Ceramic tag sheet must fit inside 320pt width"
        );

        let add_b = mapp
            .screen()
            .layout("id:nb-m-tag-add-submit")
            .unwrap()
            .expect("mobile add button layout")
            .bounds;
        assert!(
            add_b.size.height.0 >= 44.0,
            "mobile tag add CTA must be >= 44pt tall"
        );

        mapp.type_text("id:nb-tag-add-input", "移动标签")
            .expect("type mobile tag");
        mapp.press("id:nb-m-tag-add-submit")
            .expect("tap primary Add button");
        assert_eq!(
            m_snap.lock().unwrap().tags,
            vec!["#移动标签"],
            "mobile Add button must attach #移动标签"
        );

        mapp.wait_for("id:nb-m-tag-suggest-0")
            .expect("mobile existing tag suggestion mounted");
        let sug_b = mapp
            .screen()
            .layout("id:nb-m-tag-suggest-0")
            .unwrap()
            .expect("mobile suggest chip bounds")
            .bounds;
        assert!(
            sug_b.size.height.0 >= 44.0,
            "mobile suggestion chip must meet >= 44pt height"
        );
        mapp.press("id:nb-m-tag-suggest-0")
            .expect("1-tap attach existing tag on mobile");
        assert_eq!(
            m_snap.lock().unwrap().tags,
            vec!["#移动标签", "#待办"],
            "1-tap suggestion must attach #待办"
        );

        mapp.press("id:nb-m-tag-applied-0")
            .expect("1-tap remove applied tag on mobile");
        assert_eq!(
            m_snap.lock().unwrap().tags,
            vec!["#待办"],
            "tapping applied chip in mobile sheet must remove tag"
        );

        mapp.press("id:nb-m-tag-sheet-close")
            .expect("close mobile Ceramic tag sheet");
        mapp.wait_for_gone("id:nb-m-tag-sheet", std::time::Duration::from_millis(500))
            .expect("mobile Ceramic tag sheet dismissed cleanly");
    }

    #[test]
    fn notebook_empty_scope_clears_stale_editor_and_renders_contextual_states() {
        use nsh_core::geometry::{Points, Size};
        use nsh_core::prelude::*;
        use uuid::Uuid;

        // ---- Part 1: Desktop — switching to empty Private / Trash / Search clears stale editor ----
        #[component]
        fn DesktopEmptyScopeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Notebook);
            let ch_note_id = Uuid::parse_str("00000000-0000-4000-8000-000000040001").unwrap();
            let ch_id = store.active_channel_id.get_untracked();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: ch_note_id,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "channel".into(),
                    channel_id: Some(ch_id),
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "测试".into(),
                        tags: vec!["#测试".into()],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "p1".into(),
                            text: "Channel note content".into(),
                        }],
                    },
                    dek: None,
                }]);
            nb.active_note_id.set(Some(ch_note_id));

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopEmptyScopeFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(740.0));
        let mut app = Headless::start(cfg).expect("start DesktopEmptyScopeFixture");

        // Initially on All: channel note is open in right editor.
        app.wait_for("id:nb-doc-title-input")
            .expect("channel note open in editor initially");
        app.wait_for("id:nb-editor-topbar")
            .expect("editor topbar mounted initially");

        // Switch to empty 个人私有 (0): stale channel note MUST vanish immediately!
        app.press("id:nb-scope-private")
            .expect("switch to empty Private scope");
        app.wait_for("id:nb-editor-empty")
            .expect("contextual empty canvas shown in right editor pane");
        app.wait_for("id:nb-editor-empty-topbar")
            .expect("minimal empty topbar shown");
        app.wait_for("id:nb-list-empty")
            .expect("whisper-quiet list empty hint shown");
        app.wait_for("id:nb-editor-empty-action")
            .expect("secondary New private note action shown");
        assert!(
            app.screen()
                .layout("id:nb-doc-title-input")
                .unwrap()
                .is_none(),
            "stale channel note title input must NOT remain visible in empty Private scope"
        );
        assert!(
            app.screen()
                .layout("id:nb-editor-topbar")
                .unwrap()
                .is_none(),
            "stale channel note toolbar must NOT remain visible in empty Private scope"
        );

        // Switch to empty 废纸篓 (0): calm read-only empty state with NO create button.
        app.press("id:nb-scope-trash")
            .expect("switch to empty Trash scope");
        app.wait_for("id:nb-editor-empty")
            .expect("empty trash canvas shown");
        assert!(
            app.screen()
                .layout("id:nb-editor-empty-action")
                .unwrap()
                .is_none(),
            "empty Trash state must NOT show a create CTA"
        );

        // Switch back to 个人私有 and click Secondary "新建私有笔记" -> creates Private note & opens editor!
        app.press("id:nb-scope-private")
            .expect("return to empty Private scope");
        app.wait_for("id:nb-editor-empty-action")
            .expect("New private note action visible");
        app.press("id:nb-editor-empty-action")
            .expect("create private note from empty canvas");
        app.wait_for("id:nb-doc-title-input")
            .expect("newly created private note mounted in editor");
        app.wait_for_gone("id:nb-editor-empty", std::time::Duration::from_millis(500))
            .expect("empty canvas replaced by live editor");

        // Unmatched search clears stale editor & offers Clear Search shortcut.
        app.type_text("id:notebook-search-input", "zzzz-no-hit")
            .expect("type unmatched search query");
        app.wait_for("id:nb-editor-empty")
            .expect("unmatched search clears stale editor");
        app.wait_for("id:nb-editor-empty-action")
            .expect("Clear search action shown");
        app.press("id:nb-editor-empty-action")
            .expect("tap Clear search action");
        app.wait_for("id:nb-doc-title-input")
            .expect("clearing search restores matching note in editor");

        // ---- Part 2: Mobile 320pt — contextual empty state & >= 44pt Secondary action ----
        #[component]
        fn MobileEmptyScopeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Notebook);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let ch_note_id = Uuid::parse_str("00000000-0000-4000-8000-000000040011").unwrap();
            let ch_id = store.active_channel_id.get_untracked();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: ch_note_id,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "channel".into(),
                    channel_id: Some(ch_id),
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "频道笔记".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "mp1".into(),
                            text: "Shared".into(),
                        }],
                    },
                    dek: None,
                }]);
            nb.active_note_id.set(Some(ch_note_id));

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileEmptyScopeFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileEmptyScopeFixture");

        mapp.wait_for("id:nb-ms-private")
            .expect("mobile Private scope pill mounted");
        mapp.press("id:nb-ms-private")
            .expect("tap empty Private scope on mobile");
        mapp.wait_for("id:nb-mobile-list-empty")
            .expect("mobile contextual empty state shown");
        mapp.wait_for("id:nb-mobile-empty-action")
            .expect("mobile Secondary create button shown");

        let m_empty_b = mapp
            .screen()
            .layout("id:nb-mobile-list-empty")
            .unwrap()
            .expect("mobile empty container layout")
            .bounds;
        assert!(
            m_empty_b.origin.x.0 >= -0.5 && m_empty_b.origin.x.0 + m_empty_b.size.width.0 <= 320.5,
            "mobile empty canvas must fit cleanly within 320pt width"
        );
        let m_act_b = mapp
            .screen()
            .layout("id:nb-mobile-empty-action")
            .unwrap()
            .expect("mobile empty action layout")
            .bounds;
        assert!(
            m_act_b.size.height.0 >= 44.0,
            "mobile empty action button must be >= 44pt tall, got {}",
            m_act_b.size.height.0
        );

        // Starred empty state on mobile shows calm read-only guidance (no create button).
        mapp.press("id:nb-ms-starred")
            .expect("tap empty Starred scope on mobile");
        mapp.wait_for("id:nb-mobile-list-empty")
            .expect("mobile empty starred canvas shown");
        assert!(
            mapp.screen()
                .layout("id:nb-mobile-empty-action")
                .unwrap()
                .is_none(),
            "mobile empty Starred state must NOT show a create CTA"
        );
    }

    #[test]
    fn notebook_more_menu_desktop_anchored_popover_and_mobile_ceramic_sheet() {
        use nsh_core::geometry::{Points, Size};
        use nsh_core::prelude::*;
        use uuid::Uuid;

        // ---- Part 1: Desktop (1280x740) — anchored Quiet Precision dropdown under `⋯`, NEVER bottom sheet ----
        #[component]
        fn DesktopMoreFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Notebook);
            let nid = Uuid::parse_str("00000000-0000-4000-8000-000000050001").unwrap();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: nid,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "桌面更多菜单测试".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "p1".into(),
                            text: "Body".into(),
                        }],
                    },
                    dek: None,
                }]);
            nb.active_note_id.set(Some(nid));

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopMoreFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(740.0));
        let mut app = Headless::start(cfg).expect("start DesktopMoreFixture");

        app.wait_for("id:nb-ed-more-btn")
            .expect("desktop editor more button mounted");
        let btn_b = app
            .screen()
            .layout("id:nb-ed-more-btn")
            .unwrap()
            .expect("more btn bounds")
            .bounds;

        app.press("id:nb-ed-more-btn")
            .expect("open desktop anchored more menu");
        app.wait_for("id:nb-more-popover")
            .expect("desktop anchored Quiet Precision menu card mounted");
        assert!(
            app.screen().layout("id:nb-more-sheet").unwrap().is_none(),
            "desktop `⋯` button must NEVER open a mobile bottom sheet"
        );
        assert!(
            app.screen()
                .layout("id:nb-more-sheet-backdrop")
                .unwrap()
                .is_none(),
            "desktop `⋯` dropdown must NOT dim the screen with a modal sheet backdrop"
        );

        let pop_b = app
            .screen()
            .layout("id:nb-more-popover")
            .unwrap()
            .expect("desktop more popover bounds")
            .bounds;
        let btn_bottom = btn_b.origin.y.0 + btn_b.size.height.0;
        assert!(
            pop_b.origin.y.0 >= btn_bottom - 2.0 && pop_b.origin.y.0 <= btn_bottom + 24.0,
            "desktop more menu must anchor directly below `⋯` button (btn_bottom={}, pop_y={})",
            btn_bottom,
            pop_b.origin.y.0
        );
        assert!(
            pop_b.origin.x.0 > 700.0 && pop_b.size.width.0 <= 265.0,
            "desktop more menu must be compact and right-aligned near `⋯` (x={}, w={})",
            pop_b.origin.x.0,
            pop_b.size.width.0
        );

        app.wait_for("id:nb-sh-pin").expect("pin row visible");
        app.wait_for("id:nb-sh-mode-toggle")
            .expect("markdown mode toggle visible");
        app.wait_for("id:nb-sh-security")
            .expect("security settings row visible");
        app.wait_for("id:nb-sh-trash")
            .expect("isolated danger trash row visible");

        app.press_key("Escape")
            .expect("Escape closes desktop anchored more menu");
        app.wait_for_gone("id:nb-more-popover", std::time::Duration::from_millis(500))
            .expect("desktop more menu dismissed on Escape");

        // Re-open & click pin action -> closes menu cleanly.
        app.press("id:nb-ed-more-btn").expect("re-open more menu");
        app.wait_for("id:nb-sh-pin").expect("pin row mounted");
        app.press("id:nb-sh-pin").expect("toggle pin");
        app.wait_for_gone("id:nb-more-popover", std::time::Duration::from_millis(500))
            .expect("desktop more menu closed after action");

        // Desktop `+ 新建` opens compact anchored dropdown menu directly under button (NO dimmed modal dialog).
        let new_btn_b = app
            .screen()
            .layout("id:notebook-new-note-btn")
            .unwrap()
            .expect("new note btn layout")
            .bounds;
        app.press("id:notebook-new-note-btn")
            .expect("open desktop anchored new-note menu");
        app.wait_for("id:nb-new-template-popover")
            .expect("desktop new-note anchored popover mounted");
        assert!(
            app.screen()
                .layout("id:nb-new-template-dialog")
                .unwrap()
                .is_none()
                && app
                    .screen()
                    .layout("id:nb-new-template-sheet")
                    .unwrap()
                    .is_none(),
            "desktop `+ 新建` must open anchored dropdown menu, not modal dialog or mobile sheet"
        );
        let new_pop_b = app
            .screen()
            .layout("id:nb-new-template-popover")
            .unwrap()
            .expect("new-note popover bounds")
            .bounds;
        let new_btn_bottom = new_btn_b.origin.y.0 + new_btn_b.size.height.0;
        assert!(
            new_pop_b.origin.y.0 >= new_btn_bottom - 2.0
                && new_pop_b.origin.y.0 <= new_btn_bottom + 24.0,
            "desktop new-note menu must anchor directly beneath `+ 新建`"
        );
        app.press_key("Escape")
            .expect("Escape closes new-note menu");
        app.wait_for_gone(
            "id:nb-new-template-popover",
            std::time::Duration::from_millis(500),
        )
        .expect("new-note popover dismissed on Escape");

        // Desktop TOC & `+ 插入` popovers anchor to their buttons and dismiss cleanly on Escape.
        let toc_btn_b = app
            .screen()
            .layout("id:nb-ed-toc-btn")
            .unwrap()
            .expect("toc btn bounds")
            .bounds;
        app.press("id:nb-ed-toc-btn")
            .expect("open anchored TOC popover");
        app.wait_for("id:nb-toc-popover")
            .expect("anchored TOC popover mounted");
        let toc_pop_b = app
            .screen()
            .layout("id:nb-toc-popover")
            .unwrap()
            .expect("toc popover bounds")
            .bounds;
        let toc_right_edge = toc_btn_b.origin.x.0 + toc_btn_b.size.width.0;
        let toc_pop_right = toc_pop_b.origin.x.0 + toc_pop_b.size.width.0;
        assert!(
            (toc_pop_right - toc_right_edge).abs() <= 16.0,
            "TOC popover must align to TOC button right edge (btn_r={}, pop_r={})",
            toc_right_edge,
            toc_pop_right
        );
        app.press_key("Escape").expect("Escape closes TOC popover");
        app.wait_for_gone("id:nb-toc-popover", std::time::Duration::from_millis(500))
            .expect("TOC popover dismissed on Escape");

        let slash_btn_b = app
            .screen()
            .layout("id:nb-ins-slash")
            .unwrap()
            .expect("slash btn bounds")
            .bounds;
        app.press("id:nb-ins-slash")
            .expect("open anchored insert popover");
        app.wait_for("id:nb-slash-popover")
            .expect("anchored insert popover mounted");
        let slash_pop_b = app
            .screen()
            .layout("id:nb-slash-popover")
            .unwrap()
            .expect("slash popover bounds")
            .bounds;
        assert!(
            slash_pop_b.origin.y.0 + slash_pop_b.size.height.0 <= slash_btn_b.origin.y.0 + 2.0,
            "insert popover must anchor cleanly above `+ 插入` button"
        );
        app.press_key("Escape")
            .expect("Escape closes insert popover");
        app.wait_for_gone("id:nb-slash-popover", std::time::Duration::from_millis(500))
            .expect("insert popover dismissed on Escape");

        // ---- Part 2: Mobile (320x680) — Ceramic Bottom Sheet with 4-Tile Quick Bar ----
        #[component]
        fn MobileMoreFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Notebook);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let nid = Uuid::parse_str("00000000-0000-4000-8000-000000050011").unwrap();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: nid,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "移动端更多抽屉".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "mp1".into(),
                            text: "Mobile body".into(),
                        }],
                    },
                    dek: None,
                }]);
            nb.active_note_id.set(Some(nid));
            nb.mobile_detail_open.set(true);

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileMoreFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileMoreFixture");

        mapp.wait_for("id:nb-m-detail-more")
            .expect("mobile detail more button mounted");
        mapp.press("id:nb-m-detail-more")
            .expect("open mobile Ceramic more sheet");
        mapp.wait_for("id:nb-more-sheet")
            .expect("mobile Ceramic more sheet opened");
        let sh_b = mapp
            .screen()
            .layout("id:nb-more-sheet")
            .unwrap()
            .expect("mobile sheet bounds")
            .bounds;
        assert!(
            sh_b.origin.x.0 >= -0.5 && sh_b.origin.x.0 + sh_b.size.width.0 <= 320.5,
            "mobile more sheet must fit cleanly inside 320pt width"
        );

        // Verify 4 quick tiles share a single horizontal row (compact ergonomic layout).
        let pin_b = mapp
            .screen()
            .layout("id:nb-sh-pin")
            .unwrap()
            .expect("pin quick tile")
            .bounds;
        let lock_b = mapp
            .screen()
            .layout("id:nb-sh-lock-on")
            .unwrap()
            .expect("lock quick tile")
            .bounds;
        let share_b = mapp
            .screen()
            .layout("id:nb-sh-share")
            .unwrap()
            .expect("share quick tile")
            .bounds;
        assert!(
            (pin_b.origin.y.0 - share_b.origin.y.0).abs() < 2.0
                && (pin_b.origin.y.0 - lock_b.origin.y.0).abs() < 2.0,
            "mobile 4 quick tiles must align on one horizontal row (pin_y={}, lock_y={}, share_y={})",
            pin_b.origin.y.0,
            lock_b.origin.y.0,
            share_b.origin.y.0
        );
        let sheet_texts = mapp.screen().texts();
        assert!(
            sheet_texts.iter().any(|t| t.contains("独立加锁")),
            "mobile lock quick tile must render localized Chinese label: {sheet_texts:?}"
        );
        assert!(
            !sheet_texts
                .iter()
                .any(|t| t.contains("notebookAction") || t.contains("notebookEdit")),
            "mobile more sheet must never leak raw missing i18n keys: {sheet_texts:?}"
        );
        mapp.wait_for("id:nb-sh-mode-toggle")
            .expect("mobile sheet markdown toggle visible");
        mapp.wait_for("id:nb-sh-trash")
            .expect("mobile sheet isolated danger trash row visible");

        mapp.press("id:nb-more-sheet-close")
            .expect("close mobile Ceramic more sheet");
        mapp.wait_for_gone("id:nb-more-sheet", std::time::Duration::from_millis(500))
            .expect("mobile Ceramic more sheet dismissed cleanly");

        // Return to mobile list and verify `+ 新建` opens Ceramic Bottom Sheet (320pt-safe & >= 44pt target).
        mapp.press("id:rail-mobile-back")
            .expect("back to mobile note list");
        mapp.wait_for("id:nb-mobile-new-btn")
            .expect("mobile new note button visible");
        let mob_new_b = mapp
            .screen()
            .layout("id:nb-mobile-new-btn")
            .unwrap()
            .expect("mobile new btn bounds")
            .bounds;
        assert!(
            mob_new_b.size.width.0 >= 43.5 && mob_new_b.size.height.0 >= 43.5,
            "mobile new note CTA must preserve >= 44pt hit target (got {mob_new_b:?})"
        );
        mapp.press("id:nb-mobile-new-btn")
            .expect("open mobile Ceramic new-note sheet");
        mapp.wait_for("id:nb-new-template-sheet")
            .expect("mobile Ceramic new-note bottom sheet opened");
        let new_sh_b = mapp
            .screen()
            .layout("id:nb-new-template-sheet")
            .unwrap()
            .expect("mobile new-note sheet bounds")
            .bounds;
        assert!(
            new_sh_b.origin.x.0 >= -0.5 && new_sh_b.origin.x.0 + new_sh_b.size.width.0 <= 320.5,
            "mobile new-note Ceramic sheet must fit inside 320pt width"
        );
        mapp.press("id:nb-tpl-cancel")
            .expect("close mobile new-note sheet");
        mapp.wait_for_gone(
            "id:nb-new-template-sheet",
            std::time::Duration::from_millis(500),
        )
        .expect("mobile new-note sheet dismissed cleanly");
    }

    #[test]
    fn notebook_share_dialog_reactive_members_channel_picker_and_mobile_320pt() {
        use nsh_core::geometry::{Points, Size};
        use nsh_core::prelude::*;
        use std::sync::{Arc, Mutex};
        use uuid::Uuid;

        let saved_scope: Arc<Mutex<(String, Option<Uuid>)>> =
            Arc::new(Mutex::new((String::new(), None)));
        type ShareSnapSlot = std::sync::OnceLock<Mutex<Option<Arc<Mutex<(String, Option<Uuid>)>>>>>;
        static SHARE_SNAP: ShareSnapSlot = std::sync::OnceLock::new();
        *SHARE_SNAP.get_or_init(|| Mutex::new(None)).lock().unwrap() =
            Some(Arc::clone(&saved_scope));

        // ---- Part 1: Desktop — async member keys react live, channel picker & private save work ----
        #[component]
        fn DesktopShareFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Notebook);
            let ch_ids: Vec<Uuid> = store.channels.with_untracked(|chs| {
                chs.iter()
                    .filter(|c| c.kind != "dm")
                    .map(|c| c.id)
                    .collect()
            });
            let first_ch = ch_ids
                .first()
                .copied()
                .unwrap_or_else(|| store.active_channel_id.get_untracked());
            let nid = Uuid::parse_str("00000000-0000-4000-8000-000000060001").unwrap();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: nid,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "channel".into(),
                    channel_id: Some(first_ch),
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "产品需求评审".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "sp1".into(),
                            text: "Encrypted share test".into(),
                        }],
                    },
                    dek: None,
                }]);
            nb.active_note_id.set(Some(nid));

            effect(move || {
                let cur = nb.notes.with(|all| {
                    all.iter()
                        .find(|n| n.id == nid)
                        .map(|n| (n.scope.clone(), n.channel_id))
                        .unwrap_or_default()
                });
                if let Some(arc) = SHARE_SNAP.get().and_then(|m| m.lock().unwrap().clone()) {
                    *arc.lock().unwrap() = cur;
                }
            });

            // Helper trigger simulating async server response with 1 ready + 1 pending member
            let inject_members = oarchat_ui::ui_pressable("t-inject-async-members", move || {
                nb.channel_member_keys_loading.set(false);
                nb.channel_member_keys.set(vec![
                    oarchat_protocol::notebook::NotebookMemberKeyDto {
                        user_id: Uuid::new_v4(),
                        display_name: "Alice".into(),
                        x25519_public_key_b64: "ready_pubkey_b64".into(),
                        key_fingerprint: "ABCD".into(),
                    },
                    oarchat_protocol::notebook::NotebookMemberKeyDto {
                        user_id: Uuid::new_v4(),
                        display_name: "Bob".into(),
                        x25519_public_key_b64: String::new(),
                        key_fingerprint: String::new(),
                    },
                ]);
            })
            .w(px(10.0))
            .h(px(10.0));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
                .child(crate::panels::active_overlay_layer(store))
                .child(inject_members.absolute().top(px(0.0)).left(px(0.0)))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopShareFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(740.0));
        let mut app = Headless::start(cfg).expect("start DesktopShareFixture");

        app.wait_for("id:nb-ed-share-btn")
            .expect("desktop share button mounted");
        app.press("id:nb-ed-share-btn")
            .expect("open redesigned share dialog");
        app.wait_for("id:nb-share-dialog")
            .expect("share dialog opened");
        app.wait_for("id:nb-share-channel-picker")
            .expect("channel picker mounted");
        app.wait_for("id:nb-share-members-list")
            .expect("reactive member readiness card mounted");
        app.wait_for("id:nb-share-send-card-row")
            .expect("optional send-card toggle row mounted");

        // Async member keys arriving after dialog open MUST update live (no frozen 0/0!).
        app.press("id:t-inject-async-members")
            .expect("simulate async member keys response");
        let texts = app.screen().texts();
        assert!(
            texts.iter().any(|t| t.contains("1/2 已就绪")),
            "members list must reactively update to 1/2 已就绪, got {texts:?}"
        );
        assert!(
            texts.contains(&"Alice") && texts.contains(&"Bob"),
            "both ready (Alice) and pending (Bob) members must render"
        );
        assert!(
            texts.iter().any(|t| t.contains("未开通")),
            "pending member without notebook vault must show 未开通 badge"
        );

        // Switching to Private replaces broken '无需发送' copy with actionable '设为仅自己可见'.
        app.press("id:nb-share-opt-private")
            .expect("select Only Me option");
        assert!(
            app.screen()
                .layout("id:nb-share-members-list")
                .unwrap()
                .is_none(),
            "member list hides cleanly when Only Me is selected"
        );
        let priv_texts = app.screen().texts();
        assert!(
            priv_texts.contains(&"设为仅自己可见"),
            "unsharing a channel note must show '设为仅自己可见', got {priv_texts:?}"
        );
        app.press("id:nb-share-save")
            .expect("save switch to private");
        app.wait_for_gone("id:nb-share-dialog", std::time::Duration::from_millis(500))
            .expect("share dialog closed after save");
        assert_eq!(
            saved_scope.lock().unwrap().0,
            "private",
            "note scope must update cleanly to private"
        );

        // ---- Part 2: Mobile 320pt narrow viewport safety & >= 44pt targets ----
        #[component]
        fn MobileShareFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Notebook);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let first_ch = store.active_channel_id.get_untracked();
            let nid = Uuid::parse_str("00000000-0000-4000-8000-000000060011").unwrap();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: nid,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "channel".into(),
                    channel_id: Some(first_ch),
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "移动端共享".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "msp1".into(),
                            text: "Mobile share".into(),
                        }],
                    },
                    dek: None,
                }]);
            nb.active_note_id.set(Some(nid));
            nb.share_selected_scope.set("channel".into());
            nb.share_selected_channel_id.set(Some(first_ch));
            store
                .overlay
                .set(Some(crate::state::ActiveOverlay::NotebookShare(nid)));

            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileShareFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileShareFixture");

        mapp.wait_for("id:nb-share-dialog")
            .expect("mobile share dialog opened");
        let dlg_b = mapp
            .screen()
            .layout("id:nb-share-dialog")
            .unwrap()
            .expect("mobile share dialog bounds")
            .bounds;
        assert!(
            dlg_b.origin.x.0 >= -0.5 && dlg_b.origin.x.0 + dlg_b.size.width.0 <= 320.5,
            "mobile share dialog must fit inside 320pt width"
        );
        let save_b = mapp
            .screen()
            .layout("id:nb-share-save")
            .unwrap()
            .expect("mobile save btn layout")
            .bounds;
        assert!(
            save_b.size.height.0 >= 44.0,
            "mobile share primary button must be >= 44pt tall, got {}",
            save_b.size.height.0
        );
        mapp.wait_for("id:nb-share-members-list")
            .expect("mobile member list mounted");
        mapp.wait_for("id:nb-share-send-card-row")
            .expect("mobile send card toggle row mounted");
    }

    #[test]
    fn notebook_chat_card_opens_in_place_preview_desktop_and_mobile() {
        use nsh_core::geometry::{Points, Size};
        use nsh_core::prelude::*;
        use std::sync::{Arc, Mutex};
        use uuid::Uuid;

        #[derive(Default, Clone)]
        struct NavSnap {
            rail: Option<RailView>,
            right: Option<RightPanel>,
        }
        type NavSlot = std::sync::OnceLock<Mutex<Option<Arc<Mutex<NavSnap>>>>>;
        let d_nav = Arc::new(Mutex::new(NavSnap::default()));
        static DESKTOP_NAV_SNAP: NavSlot = std::sync::OnceLock::new();
        *DESKTOP_NAV_SNAP
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(Arc::clone(&d_nav));

        let n1 = Uuid::parse_str("00000000-0000-4000-8000-000000070001").unwrap();
        let n2 = Uuid::parse_str("00000000-0000-4000-8000-000000070002").unwrap();
        let n3 = Uuid::parse_str("00000000-0000-4000-8000-000000070003").unwrap();

        // ---- Part 1: Desktop (1280x740) — clicking card previews in-place beside chat (no jump!) ----
        #[component]
        fn DesktopChatCardFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Home);
            let ch_id = store.active_channel_id.get_untracked();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            let n1 = Uuid::parse_str("00000000-0000-4000-8000-000000070001").unwrap();
            let n2 = Uuid::parse_str("00000000-0000-4000-8000-000000070002").unwrap();
            let n3 = Uuid::parse_str("00000000-0000-4000-8000-000000070003").unwrap();
            let now = chrono::Utc::now();
            nb.notes.set(vec![
                crate::notebook_state::DecryptedNotebookNote {
                    id: n1,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "channel".into(),
                    channel_id: Some(ch_id),
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: true,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: now,
                    updated_at: now,
                    member_count: 3,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "早期会议纪要".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "a1".into(),
                            text: "First note body".into(),
                        }],
                    },
                    dek: None,
                },
                crate::notebook_state::DecryptedNotebookNote {
                    id: n2,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "channel".into(),
                    channel_id: Some(ch_id),
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: now,
                    updated_at: now,
                    member_count: 3,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "架构设计评审".into(),
                        tags: vec!["#设计".into()],
                        blocks: vec![
                            oarchat_core::NoteBlock::Paragraph {
                                id: "b1".into(),
                                text: "这是端到端加密的实时正文摘要".into(),
                            },
                            oarchat_core::NoteBlock::Todo {
                                id: "b2".into(),
                                done: false,
                                text: "确认移动端预览手势".into(),
                            },
                        ],
                    },
                    dek: None,
                },
                crate::notebook_state::DecryptedNotebookNote {
                    id: n3,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "channel".into(),
                    channel_id: Some(ch_id),
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: true,
                    unlocked_in_session: false,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: now,
                    updated_at: now,
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "机密备忘".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "c1".into(),
                            text: "TOP_SECRET_NEVER_LEAK".into(),
                        }],
                    },
                    dek: None,
                },
            ]);
            let m2 = Uuid::new_v4();
            let m3 = Uuid::new_v4();
            store.notebook_cards.update(|m| {
                m.insert(
                    m2,
                    oarchat_protocol::notebook::NotebookCardDto {
                        note_id: n2,
                        workspace_id: Uuid::new_v4(),
                        scope: "channel".into(),
                        key_epoch: 1,
                    },
                );
                m.insert(
                    m3,
                    oarchat_protocol::notebook::NotebookCardDto {
                        note_id: n3,
                        workspace_id: Uuid::new_v4(),
                        scope: "channel".into(),
                        key_epoch: 1,
                    },
                );
            });

            effect(move || {
                let r = store.rail_view.get();
                let rp = store.right_panel.get();
                if let Some(arc) = DESKTOP_NAV_SNAP
                    .get()
                    .and_then(|m| m.lock().unwrap().clone())
                {
                    let mut s = arc.lock().unwrap();
                    s.rail = Some(r);
                    s.right = Some(rp);
                }
            });

            view()
                .size_full()
                .flex_row()
                .child(
                    view()
                        .flex_1()
                        .p(px(16.0))
                        .flex_col()
                        .gap(px(10.0))
                        .child(crate::notebook_view::render_notebook_card_el(
                            store, m2, false,
                        ))
                        .child(crate::notebook_view::render_notebook_card_el(
                            store, m3, false,
                        )),
                )
                .child(when(
                    move || store.right_panel.get() == RightPanel::ChannelNotebook,
                    move || {
                        view()
                            .w(px(400.0))
                            .h_full()
                            .child(crate::notebook_view::channel_notebook_panel(store))
                    },
                ))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopChatCardFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(740.0));
        let mut app = Headless::start(cfg).expect("start DesktopChatCardFixture");

        app.wait_for(&format!("id:chat-notebook-card-{n2}"))
            .expect("shared note card mounted");
        let card_texts = app.screen().texts();
        assert!(
            card_texts.contains(&"架构设计评审")
                && card_texts
                    .iter()
                    .any(|t| t.contains("端到端加密的实时正文摘要"))
                && card_texts.contains(&"0/1")
                && card_texts.contains(&"#设计"),
            "unlocked chat card must display locally-decrypted rich preview, got {card_texts:?}"
        );
        assert!(
            !card_texts
                .iter()
                .any(|t| t.contains("TOP_SECRET_NEVER_LEAK")),
            "single-locked chat card must NEVER leak body plaintext"
        );

        // Clicking card opens in-place side preview WITHOUT jumping to RailView::Notebook!
        app.press(&format!("id:chat-notebook-card-{n2}"))
            .expect("click chat card to preview in-place");
        app.wait_for("id:channel-notebook-panel")
            .expect("docked channel notebook preview panel opened");
        app.wait_for("id:nb-rnb-note-preview")
            .expect("targeted note preview mounted");
        app.wait_for("id:nb-rnb-note-switcher")
            .expect("multi-note switcher mounted for channel with 2+ notes");
        {
            let snap = d_nav.lock().unwrap();
            assert_eq!(
                snap.rail,
                Some(RailView::Home),
                "clicking chat note card must STAY in chat (RailView::Home), NOT jump to Notebook"
            );
            assert_eq!(snap.right, Some(RightPanel::ChannelNotebook));
        }
        // Opens in calm Read Preview mode by default (no edit title input or quick-todo bar yet).
        assert!(
            app.screen()
                .layout("id:nb-doc-title-input")
                .unwrap()
                .is_none(),
            "in-place preview must open in calm Read Preview mode first"
        );
        let prev_texts = app.screen().texts();
        assert!(
            prev_texts.iter().any(|t| t.contains("确认移动端预览手势")),
            "in-place preview must display exact clicked note (n2), not first pinned note (n1)"
        );

        // Toggle Edit in-place inside side preview panel!
        app.press("id:nb-rnb-edit-toggle")
            .expect("toggle inline editing inside preview panel");
        app.wait_for("id:nb-doc-title-input")
            .expect("inline editing activated inside side panel");
        app.wait_for("id:nb-rnb-quick-todo")
            .expect("quick-todo input shown in side panel edit mode");

        // Clicking single-locked note card opens Single-Note Lock Gate inside side panel (zero bypass!).
        app.press(&format!("id:chat-notebook-card-{n3}"))
            .expect("click single-locked card");
        let locked_texts = app.screen().texts();
        assert!(
            !locked_texts
                .iter()
                .any(|t| t.contains("TOP_SECRET_NEVER_LEAK")),
            "single-locked note in side preview must stay behind lock gate"
        );

        // Explicit Expand button transitions to full-screen Notebook workspace.
        app.press(&format!("id:chat-notebook-card-{n2}"))
            .expect("re-select n2");
        app.press("id:nb-rnb-expand")
            .expect("explicitly expand note in full-screen Notebook");
        {
            let snap = d_nav.lock().unwrap();
            assert_eq!(
                snap.rail,
                Some(RailView::Notebook),
                "explicit Expand button must transition to RailView::Notebook"
            );
            assert_eq!(snap.right, Some(RightPanel::None));
        }

        // ---- Part 2: Mobile (320x680) — full-width tappable card opens in-chat preview route ----
        let m_nav = Arc::new(Mutex::new(NavSnap::default()));
        static MOBILE_NAV_SNAP: NavSlot = std::sync::OnceLock::new();
        *MOBILE_NAV_SNAP
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(Arc::clone(&m_nav));

        #[component]
        fn MobileChatCardFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Home);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets {
                    safe_top: 47.0,
                    safe_bottom: 34.0,
                    ..Default::default()
                },
            });
            let ch_id = store.active_channel_id.get_untracked();
            let nb = store.notebook;
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            let n2 = Uuid::parse_str("00000000-0000-4000-8000-000000070002").unwrap();
            let now = chrono::Utc::now();
            nb.notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: n2,
                    workspace_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    scope: "channel".into(),
                    channel_id: Some(ch_id),
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: now,
                    updated_at: now,
                    member_count: 2,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "移动端就地预览".into(),
                        tags: vec!["#iOS".into()],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "mb1".into(),
                            text: "在对话内直接预览笔记".into(),
                        }],
                    },
                    dek: None,
                }]);
            let m2 = Uuid::new_v4();
            store.notebook_cards.update(|m| {
                m.insert(
                    m2,
                    oarchat_protocol::notebook::NotebookCardDto {
                        note_id: n2,
                        workspace_id: Uuid::new_v4(),
                        scope: "channel".into(),
                        key_epoch: 1,
                    },
                );
            });
            effect(move || {
                let r = store.rail_view.get();
                let rp = store.right_panel.get();
                if let Some(arc) = MOBILE_NAV_SNAP
                    .get()
                    .and_then(|m| m.lock().unwrap().clone())
                {
                    let mut s = arc.lock().unwrap();
                    s.rail = Some(r);
                    s.right = Some(rp);
                }
            });

            view().size_full().relative().child(dynamic(move || {
                if store.right_panel.get() == RightPanel::ChannelNotebook {
                    crate::notebook_view::channel_notebook_panel(store)
                } else {
                    view().size_full().p(px(12.0)).child(
                        crate::notebook_view::render_notebook_card_el(store, m2, true),
                    )
                }
            }))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileChatCardFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileChatCardFixture");

        let card_sel = format!("id:chat-notebook-card-{n2}");
        mapp.wait_for(&card_sel).expect("mobile chat card mounted");
        let mc_b = mapp
            .screen()
            .layout(&card_sel)
            .unwrap()
            .expect("mobile card bounds")
            .bounds;
        assert!(
            mc_b.size.height.0 >= 56.0 && mc_b.origin.x.0 + mc_b.size.width.0 <= 320.5,
            "mobile chat card must be >= 56pt tall and fit 320pt width"
        );

        mapp.press(&card_sel)
            .expect("tap mobile chat card to preview in-place");
        mapp.wait_for("id:channel-notebook-panel")
            .expect("mobile in-chat preview screen mounted");
        {
            let snap = m_nav.lock().unwrap();
            assert_eq!(snap.rail, Some(RailView::Home));
            assert_eq!(snap.right, Some(RightPanel::ChannelNotebook));
        }
        let hdr_b = mapp
            .screen()
            .layout("id:right-inspector-header")
            .unwrap()
            .expect("mobile preview header bounds")
            .bounds;
        assert!(
            hdr_b.origin.y.0.abs() <= 0.5 && (hdr_b.size.height.0 - 99.0).abs() <= 1.0,
            "mobile channel notebook header must align full-bleed to 52 + safe_top(47) = 99pt (got {hdr_b:?})"
        );
        let back_b = mapp
            .screen()
            .layout("id:right-panel-close")
            .unwrap()
            .expect("mobile preview back btn bounds")
            .bounds;
        let exp_b = mapp
            .screen()
            .layout("id:nb-rnb-expand")
            .unwrap()
            .expect("mobile preview expand btn bounds")
            .bounds;
        assert!(
            (back_b.origin.x.0 - 4.0).abs() <= 1.0
                && back_b.origin.y.0 >= 46.5
                && back_b.size.width.0 >= 44.0
                && back_b.size.height.0 >= 44.0
                && exp_b.size.width.0 >= 44.0
                && exp_b.size.height.0 >= 44.0,
            "mobile preview header controls must align to 4pt left grid and >= 44x44pt targets (back={back_b:?}, exp={exp_b:?})"
        );
        mapp.press("id:right-panel-close")
            .expect("tap back to return straight to mobile chat");
        mapp.wait_for(&card_sel)
            .expect("returned seamlessly to mobile channel chat");
        let _ = n1;
    }

    #[test]
    fn notebook_folders_desktop_tree_create_filter_move_and_safe_delete() {
        use std::sync::{Arc, Mutex, OnceLock};
        use std::time::Duration;
        use uuid::Uuid;

        #[derive(Default)]
        struct Snap {
            folder_count: usize,
            note_count: usize,
            design_parent: Option<Uuid>,
            n1_folder: Option<Uuid>,
            specs_id: Option<Uuid>,
            specs_can_be_parent: bool,
        }
        static SNAP: OnceLock<Mutex<Option<Arc<Mutex<Snap>>>>> = OnceLock::new();

        let snap = Arc::new(Mutex::new(Snap::default()));
        *SNAP.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(Arc::clone(&snap));

        let f1_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0001);
        let f2_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0002);
        let f3_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0003);
        let n1_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0001);
        let n2_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0002);

        #[component]
        fn DesktopFoldersFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.rail_view.set(RailView::Notebook);
            let f2 = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0002);
            let n1 = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0001);
            effect(move || {
                let fs = store.notebook.folders.get();
                let ns = store.notebook.notes.get();
                if let Some(arc) = SNAP.get().and_then(|m| m.lock().unwrap().clone()) {
                    let mut s = arc.lock().unwrap();
                    s.folder_count = fs.len();
                    s.note_count = ns.len();
                    s.design_parent = fs
                        .iter()
                        .find(|f| f.id == f2)
                        .and_then(|f| f.parent_folder_id);
                    s.n1_folder = ns.iter().find(|n| n.id == n1).and_then(|n| n.folder_id);
                    s.specs_id = fs.iter().find(|f| f.payload.name == "Specs").map(|f| f.id);
                    s.specs_can_be_parent = s.specs_id.is_some_and(|sid| {
                        crate::notebook_state::NotebookClientState::can_assign_folder_parent(
                            &fs,
                            None,
                            Some(sid),
                        )
                    });
                }
            });
            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopFoldersFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(840.0));
        let mut app = Headless::start(cfg).expect("start DesktopFoldersFixture");
        let gone = Duration::from_secs(3);

        app.wait_for("id:nb-dir-folders-section")
            .expect("desktop folders section mounted");
        app.wait_for("id:nb-scope-unfiled")
            .expect("unfiled scope row mounted");
        app.wait_for(&format!("id:nb-folder-row-{f1_id}"))
            .expect("Projects root folder mounted");
        app.wait_for(&format!("id:nb-folder-row-{f2_id}"))
            .expect("Design System nested folder mounted while Projects expanded");
        app.wait_for(&format!("id:nb-folder-row-{f3_id}"))
            .expect("Personal Notes root folder mounted");

        // Collapse & expand Projects tree node.
        app.press(&format!("id:nb-folder-toggle-{f1_id}"))
            .expect("collapse Projects");
        app.wait_for_gone(&format!("id:nb-folder-row-{f2_id}"), gone)
            .expect("Design System hidden when Projects collapsed");
        app.press(&format!("id:nb-folder-toggle-{f1_id}"))
            .expect("re-expand Projects");
        app.wait_for(&format!("id:nb-folder-row-{f2_id}"))
            .expect("Design System visible again");

        // Filter by Unfiled -> shows n2 and hides n1.
        app.press("id:nb-scope-unfiled").expect("select Unfiled");
        app.wait_for(&format!("id:nb-card-{n2_id}"))
            .expect("unfiled note visible");
        app.wait_for_gone(&format!("id:nb-card-{n1_id}"), gone)
            .expect("filed note hidden under Unfiled");

        // Filter by Projects -> shows folder breadcrumb banner, subfolder pill, and recursive child note n1.
        app.press(&format!("id:nb-folder-row-{f1_id}"))
            .expect("select Projects folder");
        app.wait_for("id:nb-list-folder-banner")
            .expect("folder banner mounted");
        app.wait_for(&format!("id:nb-list-sub-{f2_id}"))
            .expect("Design System subfolder pill mounted");
        app.wait_for(&format!("id:nb-card-{n1_id}"))
            .expect("child folder note visible under parent folder");

        // Create a 3rd-level folder ("Specs") inside Design System (depth 1 -> depth 2).
        app.press("id:nb-dir-new-folder-btn")
            .expect("open create folder dialog");
        app.wait_for("id:nb-folder-editor-dialog")
            .expect("folder editor dialog mounted");
        app.press(&format!("id:nb-folder-parent-{f2_id}"))
            .expect("select Design System as parent");
        app.press("id:nb-folder-color-2")
            .expect("select Emerald mineral tint");
        app.type_text("id:nb-folder-name-input", "Specs")
            .expect("type folder name");
        app.press("id:nb-folder-editor-submit")
            .expect("create level-3 folder");
        app.wait_for_gone("id:nb-folder-editor-dialog", gone)
            .expect("folder editor dialog closed");

        let specs_id = {
            let s = snap.lock().unwrap();
            assert_eq!(s.folder_count, 4);
            assert!(
                !s.specs_can_be_parent,
                "level-3 folder must not allow a 4th nesting level"
            );
            s.specs_id.expect("Specs folder created")
        };

        // Re-open dialog and verify level-3 Specs is excluded from valid parent candidates.
        app.press("id:nb-dir-new-folder-btn")
            .expect("reopen create folder dialog");
        app.wait_for("id:nb-folder-editor-dialog")
            .expect("dialog mounted");
        assert!(
            app.screen()
                .layout(&format!("id:nb-folder-parent-{specs_id}"))
                .unwrap()
                .is_none(),
            "level-3 folder must not be selectable as parent in UI"
        );
        app.press("id:nb-folder-editor-cancel")
            .expect("close dialog");
        app.wait_for_gone("id:nb-folder-editor-dialog", gone)
            .expect("dialog dismissed");

        // Move n1 via Editor Topbar anchored folder picker popover -> Personal Notes.
        app.wait_for("id:nb-ed-folder-crumb")
            .expect("editor topbar folder breadcrumb visible");
        app.press("id:nb-ed-folder-crumb")
            .expect("open anchored folder picker popover");
        app.wait_for("id:nb-ed-folder-popover")
            .expect("folder picker popover mounted");
        app.press(&format!("id:nb-fp-folder-{f3_id}"))
            .expect("move n1 into Personal Notes");
        app.wait_for_gone("id:nb-ed-folder-popover", gone)
            .expect("folder picker closed");
        assert_eq!(snap.lock().unwrap().n1_folder, Some(f3_id));

        // Open folder actions menu on Projects and trigger safe non-destructive deletion.
        app.press(&format!("id:nb-folder-more-{f1_id}"))
            .expect("open folder actions menu");
        app.wait_for("id:nb-ctx-folder-delete")
            .expect("delete folder menu item visible");
        app.press("id:nb-ctx-folder-delete")
            .expect("open confirm delete folder dialog");
        app.wait_for("id:nb-confirm-delete-folder")
            .expect("confirm delete folder dialog mounted");
        app.press("id:nb-confirm-delete-folder-confirm")
            .expect("confirm safe non-destructive delete");
        app.wait_for_gone("id:nb-confirm-delete-folder", gone)
            .expect("confirm dialog closed");
        app.wait_for_gone(&format!("id:nb-folder-row-{f1_id}"), gone)
            .expect("Projects folder removed from tree");

        {
            let s = snap.lock().unwrap();
            assert_eq!(s.folder_count, 3, "Projects removed, remaining 3 kept");
            assert_eq!(
                s.design_parent, None,
                "Design System must be promoted to root on Projects delete"
            );
            assert_eq!(
                s.note_count, 3,
                "deleting a folder must NEVER delete any notes"
            );
        }
    }

    #[test]
    fn notebook_folders_mobile_nav_card_tree_and_move_sheet_320px_safe() {
        use std::time::Duration;
        use uuid::Uuid;

        let f1_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0001);
        let f2_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0002);
        let n1_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0001);

        #[component]
        fn MobileFoldersFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.set_locale_preference(LocalePreference::ZhCn);
            store.rail_view.set(RailView::Notebook);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets {
                    safe_top: 47.0,
                    safe_bottom: 34.0,
                    ..Default::default()
                },
            });
            view()
                .size_full()
                .relative()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<MobileFoldersFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut app = Headless::start(cfg).expect("start MobileFoldersFixture");
        let gone = Duration::from_secs(3);

        // List screen: Unfiled chip + Ceramic Folders Card fit cleanly in 320pt with >= 44pt targets.
        app.wait_for("id:nb-ms-unfiled")
            .expect("mobile Unfiled filter chip mounted");
        app.wait_for("id:nb-m-folders-card")
            .expect("mobile Ceramic folders card mounted");
        let card_b = app
            .screen()
            .layout("id:nb-m-folders-card")
            .unwrap()
            .expect("folders card bounds")
            .bounds;
        assert!(
            card_b.origin.x.0 + card_b.size.width.0 <= 320.5,
            "mobile folders card must fit 320pt width (got {card_b:?})"
        );
        let row_b = app
            .screen()
            .layout(&format!("id:nb-m-folder-row-{f1_id}"))
            .unwrap()
            .expect("folder row bounds")
            .bounds;
        assert!(
            row_b.size.height.0 >= 48.0,
            "mobile folder row must be >= 48pt touch target (got {row_b:?})"
        );

        // Open All Folders tree screen -> verify canonical 99pt iOS header & nested rows.
        app.press("id:nb-m-folders-manage")
            .expect("open All Folders screen");
        app.wait_for("id:nb-m-folders-screen")
            .expect("All Folders screen mounted");
        let hdr_b = app
            .screen()
            .layout("id:nb-m-folders-header")
            .unwrap()
            .expect("All Folders header bounds")
            .bounds;
        assert!(
            hdr_b.origin.y.0.abs() <= 0.5 && (hdr_b.size.height.0 - 99.0).abs() <= 1.0,
            "All Folders mobile header must align full-bleed to 52 + safe_top(47) = 99pt (got {hdr_b:?})"
        );
        let more_b = app
            .screen()
            .layout(&format!("id:nb-m-tree-more-{f1_id}"))
            .unwrap()
            .expect("folder tree more btn bounds")
            .bounds;
        assert!(
            more_b.size.width.0 >= 44.0 && more_b.size.height.0 >= 44.0,
            "folder tree more button must be >= 44x44pt (got {more_b:?})"
        );

        // Drill into Projects -> verify live rename updates open mobile header reactively!
        app.press(&format!("id:nb-m-tree-folder-{f1_id}"))
            .expect("open Projects folder screen");
        app.wait_for("id:nb-m-folder-screen")
            .expect("Projects folder screen mounted");
        app.press("id:nb-m-folder-more-btn")
            .expect("open folder actions sheet");
        app.wait_for("id:nb-m-folder-edit")
            .expect("edit folder action mounted");
        app.press("id:nb-m-folder-edit")
            .expect("open folder editor dialog");
        app.wait_for("id:nb-folder-editor-dialog")
            .expect("folder editor dialog mounted");
        app.type_text("id:nb-folder-name-input", " V2")
            .expect("append suffix to folder name");
        app.press("id:nb-folder-editor-submit")
            .expect("save renamed folder");
        app.wait_for_gone("id:nb-folder-editor-dialog", gone)
            .expect("folder editor closed");
        app.wait_for("text:Projects V2")
            .expect("open mobile folder header must reactively show renamed title");

        // Drill into Design System -> Note Detail -> Move to Folder Ceramic bottom sheet.
        app.wait_for(&format!("id:nb-m-sub-row-{f2_id}"))
            .expect("Design System subfolder row mounted");
        app.press(&format!("id:nb-m-sub-row-{f2_id}"))
            .expect("drill into Design System subfolder");
        app.wait_for("id:nb-m-folder-breadcrumbs")
            .expect("mobile breadcrumbs shown inside nested subfolder");
        app.wait_for(&format!("id:nb-card-{n1_id}"))
            .expect("n1 direct note visible inside Design System");

        app.press(&format!("id:nb-card-{n1_id}"))
            .expect("open n1 note detail");
        app.wait_for("id:nb-doc-folder-chip")
            .expect("tappable folder chip mounted in mobile detail meta row");
        app.press("id:nb-doc-folder-chip")
            .expect("open Move to Folder Ceramic bottom sheet");
        app.wait_for("id:nb-move-folder-sheet")
            .expect("Move to Folder Ceramic sheet mounted");
        let sheet_b = app
            .screen()
            .layout("id:nb-move-folder-sheet")
            .unwrap()
            .expect("Move to Folder sheet bounds")
            .bounds;
        assert!(
            sheet_b.origin.x.0 + sheet_b.size.width.0 <= 320.5,
            "Move to Folder sheet must fit 320pt width (got {sheet_b:?})"
        );
        app.press("id:nb-mv-unfiled")
            .expect("move note to Unfiled via bottom sheet");
        app.wait_for_gone("id:nb-move-folder-sheet", gone)
            .expect("Move to Folder sheet closed");
    }

    #[test]
    fn notebook_security_audit_locks_logout_dek_race_clip_wipe_and_ws_echo() {
        use oarchat_core::NoteBlock;
        use oarchat_ui::ui_pressable;

        #[component]
        fn AuditSecurityFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let nb = store.notebook;

            let run_checks = ui_pressable("run-security-audit", move || {
            // 1. P0 #1: With biometrics disabled, lock_vault_now enters NewDeviceUnlock
            // and biometric unlock functions MUST fail closed (never bypass!).
            crate::notebook_api::set_touch_id_enabled(store, false);
            assert!(!nb.touch_id_enabled.get_untracked());

            // Pre-populate sensitive state to verify P1 #15 wipe_decrypted_memory
            nb.set_search_query("secret query".into());
            nb.tag_filter.set(Some("#confidential".into()));
            nb.quick_todo_draft.set("unsent secret todo".into());
            nb.md_source_draft.set("# secret md draft".into());
            store
                .overlay
                .set(Some(crate::state::ActiveOverlay::NotebookSecurity));

            // P0 #4: Create a note, edit it, and verify raw_encrypted_notes stays in sync
            // with ONE single DEK across lock -> password unlock!
            crate::notebook_api::create_encrypted_note(store, "blank");
            let created_id = nb.active_note_id.get_untracked().expect("created note id");
            let created_note = nb.find_any_note(created_id).expect("created note");
            // P2: DecryptedNotebookNote Debug must NEVER expose DEK bytes
            let dbg = format!("{created_note:?}");
            assert!(dbg.contains("[REDACTED]") || dbg.contains("<redacted>"));
            // Duplicate image block must regenerate distinct image IDs (P2)
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == created_id) {
                    n.payload.title = "Audit Single DEK Note".into();
                    n.payload.blocks.push(NoteBlock::Images {
                        id: "img_blk_orig".into(),
                        layout: "grid".into(),
                        items: vec![oarchat_core::NoteImageItem {
                            id: "img_orig_1".into(),
                            blob_id: uuid::Uuid::new_v4(),
                            thumb_blob_id: None,
                            dek_b64: "AAAA".into(),
                            nonce_b64: "BBBB".into(),
                            thumb_nonce_b64: None,
                            mime: "image/png".into(),
                            width: 100,
                            height: 100,
                            size_bytes: 10,
                            caption: "cap".into(),
                            local_preview_b64: None,
                            owner_note_id: None,
                        }],
                    });
                }
            });
            crate::notebook_api::duplicate_block(store, created_id, "img_blk_orig");
            let img_ids: Vec<String> = nb
                .find_any_note(created_id)
                .unwrap()
                .payload
                .blocks
                .iter()
                .filter_map(|b| match b {
                    NoteBlock::Images { items, .. } => items.first().map(|i| i.id.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(img_ids.len(), 2);
            assert_ne!(
                img_ids[0], img_ids[1],
                "duplicate_block must regenerate image IDs"
            );

            // P1 #9: WS self-echo at version <= local version must NOT clobber unsaved edits
            let before_ver = nb.find_any_note(created_id).unwrap().version;
            let raw_echo = nb
                .raw_encrypted_notes
                .with(|all| all.iter().find(|r| r.id == created_id).cloned())
                .expect("raw encrypted dto synced on create");
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == created_id) {
                    n.payload.title = "Unsaved Typing Title".into();
                }
            });
            crate::notebook_api::handle_ws_note_upserted(
                store,
                raw_echo.workspace_id,
                created_id,
                before_ver,
            );
            assert_eq!(
                nb.find_any_note(created_id).unwrap().payload.title,
                "Unsaved Typing Title",
                "WS self-echo at <= local version must not clobber active edits"
            );

            // P1 #11: clip_message_to_notebook for a DM message must NEVER leak into a channel note!
            let dm_ch_id = uuid::Uuid::new_v4();
            let base_ch = store.channels.get_untracked().first().cloned().unwrap();
            let other_ch_id = base_ch.id;
            let mut dm_ch = base_ch;
            dm_ch.id = dm_ch_id;
            dm_ch.name = "dm-alice".into();
            dm_ch.kind = "dm".into();
            store.channels.update(|chs| chs.push(dm_ch));

            let dm_msg_id = uuid::Uuid::new_v4();
            let mut dm_msg = store.messages.get_untracked().first().cloned().unwrap();
            dm_msg.id = dm_msg_id;
            dm_msg.channel_id = dm_ch_id;
            dm_msg.body = "TOP SECRET DM CONTENT".into();
            store.messages.update(|msgs| msgs.push(dm_msg));
            nb.scope_filter
                .set(NotebookScopeFilter::Channel(other_ch_id));
            crate::notebook_api::clip_message_to_notebook(store, dm_msg_id);
            let clipped = nb
                .notes
                .get_untracked()
                .into_iter()
                .find(|n| {
                    n.payload.blocks.iter().any(|b| match b {
                        NoteBlock::Quote { text, .. } => text.contains("TOP SECRET DM CONTENT"),
                        _ => false,
                    })
                })
                .expect("DM message must be clipped to a note");
            assert_eq!(
                clipped.scope, "private",
                "DM message clipped while viewing another channel filter MUST stay private, never shared into another channel!"
            );
            assert_eq!(clipped.channel_id, None);

            // Now lock the vault!
            crate::notebook_api::lock_vault_now(store);
            assert_eq!(
                nb.vault_stage.get_untracked(),
                NotebookVaultStage::NewDeviceUnlock,
                "lock_vault_now with biometrics disabled must land in NewDeviceUnlock"
            );
            assert!(
                store.overlay.get_untracked().is_none(),
                "lock_vault_now must close ALL notebook overlays (including NotebookSecurity)"
            );
            // Verify P1 #15 full memory wipe
            assert!(nb.search_query.get_untracked().is_empty());
            assert!(nb.tag_filter.get_untracked().is_none());
            assert!(nb.quick_todo_draft.get_untracked().is_empty());
            assert!(nb.active_note_id.get_untracked().is_none());
            assert!(nb.md_source_draft.get_untracked().is_empty());
            assert!(nb.notes.get_untracked().is_empty());

            // P0 #1: Attempting biometric unlock with bio disabled MUST fail closed
            crate::notebook_api::trigger_biometric_vault_unlock(store);
            assert_eq!(
                nb.vault_stage.get_untracked(),
                NotebookVaultStage::NewDeviceUnlock,
                "biometric unlock must fail closed when disabled/unavailable"
            );
            crate::notebook_api::trigger_biometric_single_note_unlock(store, created_id);
            assert!(
                !nb.find_any_note(created_id)
                    .is_some_and(|n| n.unlocked_in_session),
                "single-note biometric unlock must fail closed when disabled/unavailable"
            );

            // P1 #11: reset_for_workspace_switch clears filters, notes, folders, and preview
            nb.scope_filter
                .set(NotebookScopeFilter::Channel(other_ch_id));
            nb.panel_preview_note.set(Some((other_ch_id, created_id)));
            nb.reset_for_workspace_switch();
            assert_eq!(nb.scope_filter.get_untracked(), NotebookScopeFilter::All);
            assert!(nb.panel_preview_note.get_untracked().is_none());
            assert!(nb.notes.get_untracked().is_empty());
            assert!(nb.folders.get_untracked().is_empty());

            // P0 #2: Verify logout captures real user ID BEFORE clearing current_user_id
            let real_uid = uuid::Uuid::from_u128(0xAAAA_BBBB_CCCC_DDDD_1111_2222_3333_4444);
            store.current_user_id.set(Some(real_uid));
            let captured = store.capture_keychain_account_for_wipe();
            assert_eq!(
                captured.map(|(u, _)| u),
                Some(real_uid),
                "logout must capture real user UUID before wiping current_user_id"
            );

            // Signal test pass on screen
            nb.error_text.set(Some("AUDIT_SECURITY_OK".into()));
        })
        .w(px(16.0))
        .h(px(16.0));

            view()
                .size_full()
                .child(run_checks)
                .child(text(move || nb.error_text.get().unwrap_or_default()))
        }

        let mut cfg = EngineConfig::new(windowed_root::<AuditSecurityFixture>());
        cfg.viewport = Size::new(Points(640.0), Points(480.0));
        let mut app = Headless::start(cfg).expect("start AuditSecurityFixture");
        app.wait_for("id:run-security-audit")
            .expect("audit trigger mounted");
        app.press("id:run-security-audit")
            .expect("execute security audit assertions");
        app.wait_for("AUDIT_SECURITY_OK")
            .expect("all P0/P1/P2 security & sync invariants must hold");
    }

    #[test]
    fn notebook_ui_audit_folder_mask_responsive_drawer_lightbox_relock_and_source_privacy() {
        use oarchat_core::NoteImageItem;
        use oarchat_ui::ui_pressable;

        // Part A: Medium breakpoint (760px < 1180pt) two-pane + directory drawer,
        // P0 #7 non-masked desktop folder input, P1 #15 Markdown source locked-note privacy
        {
            #[component]
            fn MediumAuditFixture() -> impl IntoElement {
                let store = ClientStore::init_with_fixture(Some("desktop_light"));
                store.viewport.set(oarchat_ui::ViewportProfile {
                    width: 760.0,
                    is_touch: false,
                    text_scale: 1.0,
                    reduce_motion: true,
                    ..Default::default()
                });
                let nb = store.notebook;

                let open_folder_dlg = ui_pressable("test-open-folder-dlg", move || {
                    crate::notebook_context_menu::open_folder_editor_overlay(
                        store, None, None, None,
                    );
                })
                .w(px(8.0))
                .h(px(8.0));

                let locked_id = nb
                    .notes
                    .get_untracked()
                    .iter()
                    .find(|n| n.is_locked)
                    .map(|n| n.id)
                    .expect("demo locked note");

                let enter_md_mode = ui_pressable("test-enter-md-mode", move || {
                    nb.editor_mode.set(NotebookEditorMode::MarkdownSource);
                    nb.md_source_draft.set("STALE_DRAFT".into());
                })
                .w(px(8.0))
                .h(px(8.0));

                let probe = text(move || {
                let draft_empty = nb.md_source_draft.get().is_empty();
                let folders_has_specs = nb
                    .folders
                    .get()
                    .iter()
                    .any(|f| f.payload.name == "Architecture Specs");
                let locked_is_unlocked = nb
                    .notes
                    .get()
                    .iter()
                    .find(|n| n.id == locked_id)
                    .is_some_and(|n| n.unlocked_in_session);
                format!(
                    "med:draft_empty={draft_empty} folder_ok={folders_has_specs} unlocked={locked_is_unlocked} locked_id={locked_id}"
                )
            })
            .pointer_events(PointerEvents::None)
            .absolute()
            .bottom(px(0.0))
            .left(px(0.0));

                view()
                    .size_full()
                    .relative()
                    .flex_col()
                    .child(
                        view()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .child(crate::notebook_view::notebook_pane_view(store)),
                    )
                    .child(crate::panels::active_overlay_layer(store))
                    .child(open_folder_dlg)
                    .child(enter_md_mode)
                    .child(probe)
            }

            let mut cfg = EngineConfig::new(windowed_root::<MediumAuditFixture>());
            cfg.viewport = Size::new(Points(760.0), Points(720.0));
            let mut app = Headless::start(cfg).expect("start MediumAuditFixture");
            app.wait_for("id:notebook-editor-pane")
                .expect("editor pane mounted at 760px");
            app.wait_for("id:nb-dir-drawer-btn")
                .expect("directory drawer toggle shown below 1180pt");

            // P1 #17: Editor pane must NOT be squeezed to 32pt at 760px!
            let ed_box = app
                .screen()
                .layout("id:notebook-editor-pane")
                .unwrap()
                .expect("editor bounds")
                .bounds;
            assert!(
                ed_box.size.width.0 >= 400.0,
                "at 760pt medium width, editor pane must get generous two-pane width (got {})",
                ed_box.size.width.0
            );

            // Open and dismiss directory drawer
            app.press("id:nb-dir-drawer-btn")
                .expect("open directory drawer");
            app.wait_for("id:nb-dir-drawer-backdrop")
                .expect("directory drawer backdrop mounted");
            app.press("id:nb-dir-drawer-backdrop")
                .expect("dismiss directory drawer via backdrop");
            app.wait_for_gone(
                "id:nb-dir-drawer-backdrop",
                std::time::Duration::from_secs(2),
            )
            .expect("directory drawer dismissed");

            // P0 #7: Desktop folder name input must NOT be masked and creates visible folder name
            app.press("id:test-open-folder-dlg")
                .expect("open folder editor dialog");
            app.wait_for("id:nb-folder-name-input")
                .expect("folder name input mounted");
            app.type_text("id:nb-folder-name-input", "Architecture Specs")
                .expect("type folder name");
            assert_eq!(
                app.screen()
                    .input_text("id:nb-folder-name-input")
                    .expect("query folder name input"),
                Some("Architecture Specs"),
                "desktop folder name input must receive plain visible text, NEVER password bullets"
            );
            app.press("id:nb-folder-editor-submit")
                .expect("submit new folder");
            app.wait_for_gone(
                "id:nb-folder-editor-dialog",
                std::time::Duration::from_secs(2),
            )
            .expect("folder dialog closed after create");
            assert!(
                app.screen()
                    .texts()
                    .iter()
                    .any(|t| t.contains("folder_ok=true")),
                "new folder 'Architecture Specs' must be created with visible unmasked name"
            );

            // P1 #15: Clicking a locked note card while in Markdown Source mode clears stale draft & shows gate
            let locked_id_str = app
                .screen()
                .texts()
                .into_iter()
                .find_map(|t| t.split("locked_id=").nth(1).map(str::to_string))
                .expect("locked_id in probe");
            app.press("id:test-enter-md-mode")
                .expect("enter markdown source mode with stale draft");
            app.press(&format!("id:nb-card-{locked_id_str}"))
                .expect("click locked note card while in Markdown Source mode");
            app.wait_for("id:nb-single-unlock-pw")
                .expect("single-note lock gate must show instead of Markdown source");
            assert!(
                app.screen()
                    .texts()
                    .iter()
                    .any(|t| t.contains("draft_empty=true")),
                "selecting locked note must clear md_source_draft (zero plaintext leak)"
            );
        }

        // Part B: 320px Mobile E2EE Lightbox fits strictly within 320pt, rotates, and closes on Escape
        {
            #[component]
            fn Lightbox320Fixture() -> impl IntoElement {
                let store = ClientStore::init_with_fixture(Some("mobile_light"));
                store.viewport.set(oarchat_ui::ViewportProfile {
                    width: 320.0,
                    is_touch: true,
                    text_scale: 1.0,
                    reduce_motion: true,
                    ..Default::default()
                });
                store.viewport_height.set(568.0);
                let item = NoteImageItem {
                id: "lb_320_img".into(),
                blob_id: uuid::Uuid::new_v4(),
                thumb_blob_id: None,
                dek_b64: String::new(),
                nonce_b64: String::new(),
                thumb_nonce_b64: None,
                mime: "image/png".into(),
                width: 1200,
                height: 800,
                size_bytes: 68,
                caption: "E2EE 320px Photo".into(),
                local_preview_b64: Some(
                    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==".into(),
                ),
                owner_note_id: None,
            };
                crate::notebook_api::open_notebook_image_lightbox(store, &[item], 0);
                view()
                    .size_full()
                    .relative()
                    .child(crate::panels::active_overlay_layer(store))
            }

            let mut cfg = EngineConfig::new(windowed_root::<Lightbox320Fixture>());
            cfg.viewport = Size::new(Points(320.0), Points(568.0));
            let mut app = Headless::start(cfg).expect("start Lightbox320Fixture");
            app.wait_for("id:nb-lb-img-frame")
                .expect("320px lightbox image frame mounted");
            let frame_b = app
                .screen()
                .layout("id:nb-lb-img-frame")
                .unwrap()
                .expect("image frame bounds")
                .bounds;
            assert!(
                frame_b.origin.x.0 >= -0.5 && frame_b.origin.x.0 + frame_b.size.width.0 <= 320.5,
                "lightbox image frame must fit within 320px width (got {frame_b:?})"
            );
            let close_b = app
                .screen()
                .layout("id:nb-lb-close")
                .unwrap()
                .expect("close btn bounds")
                .bounds;
            assert!(
                close_b.size.width.0 >= 44.0 && close_b.size.height.0 >= 44.0,
                "mobile lightbox close button must meet >= 44pt touch target (got {close_b:?})"
            );
            app.press("id:nb-lb-rotate").expect("rotate image 90deg");
            app.press_key("Escape")
                .expect("dismiss lightbox with Escape");
            app.wait_for_gone("id:nb-image-lightbox", std::time::Duration::from_secs(2))
                .expect("Escape key must dismiss E2EE image lightbox");
        }
    }

    #[test]
    fn notebook_audit_round2_regressions() {
        // Part A: State/security/crypto regressions (enter_local_demo, parsed_markdown_cache
        // eviction on lock/relock, scope_filter reset, finish_recovery_step offline fail-closed).
        {
            #[component]
            fn Round2StateFixture() -> impl IntoElement {
                let store = ClientStore::init_with_fixture(Some("desktop_light"));
                let nb = store.notebook;

                // 1. enter_local_demo must seed demo notebook instead of sticking on Loading
                store.live_mode.set(true);
                nb.wipe_decrypted_memory(crate::notebook_state::NotebookVaultStage::Loading);
                store.enter_local_demo();
                assert_eq!(
                    nb.vault_stage.get_untracked(),
                    crate::notebook_state::NotebookVaultStage::Unlocked,
                    "enter_local_demo must unlock seeded demo vault"
                );
                assert!(
                    nb.notes.with_untracked(|n| !n.is_empty()),
                    "enter_local_demo must seed demo notes"
                );

                // 2. parsed_markdown_cache eviction on relock_single_note and lock_vault_now
                let first_id = nb
                    .notes
                    .with_untracked(|n| n.first().expect("demo note").id);
                let cache_key = ClientStore::markdown_content_key("**top secret markdown**");
                let entry = crate::state::CachedMarkdownEntry {
                    content: std::sync::Arc::new(oarchat_markdown::parse_message(
                        "**top secret markdown**",
                    )),
                    preview_urls: std::sync::Arc::new(Vec::new()),
                };
                store
                    .parsed_markdown_cache
                    .insert(cache_key, entry.clone(), 64);
                nb.record_notebook_md_cache_key(first_id, cache_key);
                assert!(store.parsed_markdown_cache.contains_key(&cache_key));

                // Relocking single note evicts its parsed markdown entries
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == first_id) {
                        n.is_locked = true;
                        n.unlocked_in_session = true;
                    }
                });
                crate::notebook_api::relock_single_note(store, first_id);
                assert!(
                    !store.parsed_markdown_cache.contains_key(&cache_key),
                    "relock_single_note must evict parsed_markdown_cache for the relocked note"
                );

                // 3. finish_recovery_step(store, true) in live mode without session must NOT
                // clear pending_recovery_code or fall into demo Unlocked branch.
                let prev_live = store.live_mode.get_untracked();
                store.live_mode.set(true);
                store.access_token.set(None);
                nb.vault_stage
                    .set(crate::notebook_state::NotebookVaultStage::RecoveryOptional);
                nb.pending_recovery_code
                    .set(Some("AAAA-BBBB-CCCC-DDDD".to_string()));
                nb.pending_recovery_req.replace(Some(
                    oarchat_protocol::UpdateNotebookRecoveryRequest {
                        expected_vault_version: 1,
                        recovery_wrapped_master_key_b64: Some("wrap".into()),
                        recovery_wrapped_master_key_nonce_b64: Some("nonce".into()),
                    },
                ));
                crate::notebook_api::finish_recovery_step(store, true);
                assert_eq!(
                    nb.pending_recovery_code.get_untracked().as_deref(),
                    Some("AAAA-BBBB-CCCC-DDDD"),
                    "live offline finish_recovery_step must preserve pending_recovery_code"
                );
                assert!(
                    nb.pending_recovery_req.with(|r| r.is_some()),
                    "live offline finish_recovery_step must preserve pending_recovery_req"
                );
                assert_eq!(
                    nb.vault_stage.get_untracked(),
                    crate::notebook_state::NotebookVaultStage::RecoveryOptional,
                    "live offline finish_recovery_step must stay on RecoveryOptional"
                );
                assert!(
                    nb.error_text.with(Option::is_some),
                    "live offline finish_recovery_step must surface an error"
                );
                store.live_mode.set(prev_live);
                nb.pending_recovery_code.set(None);
                nb.pending_recovery_req.replace(None);
                nb.error_text.set(None);

                // 4. P0 #1: share_note_and_send_card MUST refuse un-unlocked locked notes
                // (whose payload is empty and dek == None) so server ciphertext is never overwritten.
                let orig_scope_before = nb
                    .find_any_note(first_id)
                    .expect("first_id still present")
                    .scope
                    .clone();
                let orig_epoch_before = nb
                    .find_any_note(first_id)
                    .expect("first_id still present")
                    .key_epoch;
                let any_ch = store.channels.with_untracked(|c| c.first().map(|x| x.id));
                crate::notebook_api::share_note_and_send_card(
                    store,
                    first_id,
                    "channel".to_string(),
                    any_ch,
                    false,
                );
                let after_locked_share = nb.find_any_note(first_id).expect("first_id after");
                assert_eq!(
                    after_locked_share.scope, orig_scope_before,
                    "sharing un-unlocked locked note must be rejected without mutating scope"
                );
                assert_eq!(
                    after_locked_share.key_epoch, orig_epoch_before,
                    "sharing un-unlocked locked note must not increment key_epoch"
                );

                // 5. P2: cache_note_markdown_assets clears previous note's DEKs/quotes
                let p_a = oarchat_core::NotePlaintextPayload {
                    title: "A".into(),
                    tags: vec![],
                    blocks: vec![oarchat_core::NoteBlock::Images {
                        id: "ib1".into(),
                        layout: "grid".into(),
                        items: vec![oarchat_core::NoteImageItem {
                            id: "im_a".into(),
                            blob_id: uuid::Uuid::new_v4(),
                            thumb_blob_id: None,
                            dek_b64: "secret_dek_a".into(),
                            nonce_b64: String::new(),
                            thumb_nonce_b64: None,
                            mime: "image/png".into(),
                            width: 100,
                            height: 100,
                            size_bytes: 10,
                            caption: String::new(),
                            local_preview_b64: None,
                            owner_note_id: None,
                        }],
                    }],
                };
                let p_b = oarchat_core::NotePlaintextPayload {
                    title: "B".into(),
                    tags: vec![],
                    blocks: vec![],
                };
                nb.cache_note_markdown_assets(&p_a);
                assert!(nb.md_preserved_images.with(|m| m.contains_key("im_a")));
                nb.cache_note_markdown_assets(&p_b);
                assert!(
                    nb.md_preserved_images.with(|m| m.is_empty()),
                    "cache_note_markdown_assets must clear prior note image DEKs"
                );

                // 6. P2: flush_markdown_source_if_active with mismatched note_id keeps dirty flag
                let other_id = uuid::Uuid::new_v4();
                nb.editor_mode
                    .set(crate::notebook_state::NotebookEditorMode::MarkdownSource);
                nb.md_source_dirty_note.replace(Some(first_id));
                crate::notebook_api::flush_markdown_source_if_active(store, Some(other_id));
                assert_eq!(
                    nb.md_source_dirty_note.get(),
                    Some(first_id),
                    "mismatched flush must NOT drop md_source_dirty_note"
                );
                nb.md_source_dirty_note.replace(None);
                nb.editor_mode
                    .set(crate::notebook_state::NotebookEditorMode::RichBlocks);

                // 7. P2 + W6-02: Esc/request_cancel_active_overlay on NotebookSecurity with
                // uncopied recovery code opens confirm instead of dropping the code; once
                // copied, it clears change_pw_expanded & pending_recovery_code and closes.
                nb.change_pw_expanded.set(true);
                nb.security_recovery_copied.set(false);
                nb.pending_recovery_code
                    .set(Some("1111-2222-3333-4444".into()));
                store
                    .overlay
                    .set(Some(crate::state::ActiveOverlay::NotebookSecurity));
                assert!(store.request_cancel_active_overlay());
                assert!(
                    nb.security_confirm_uncopied_close_open.get_untracked(),
                    "W6-02: Esc/back with uncopied recovery code must open confirm dialog"
                );
                assert!(
                    nb.pending_recovery_code.with_untracked(Option::is_some),
                    "W6-02: uncopied recovery code must NOT be discarded on first Esc/back"
                );
                assert!(store.request_cancel_active_overlay());
                assert!(
                    !nb.security_confirm_uncopied_close_open.get_untracked(),
                    "W6-02: second Esc/back must dismiss only the nested confirm dialog"
                );
                nb.security_recovery_copied.set(true);
                assert!(store.request_cancel_active_overlay());
                assert!(
                    !nb.change_pw_expanded.get_untracked(),
                    "Esc closing NotebookSecurity must reset change_pw_expanded"
                );
                assert!(
                    nb.pending_recovery_code.with_untracked(Option::is_none),
                    "Esc closing NotebookSecurity must clear pending_recovery_code"
                );

                // 7b. P2: direct close_overlay() on NotebookSecurity also clears change_pw_expanded & pending_recovery_code
                nb.change_pw_expanded.set(true);
                nb.security_recovery_copied.set(false);
                nb.pending_recovery_code
                    .set(Some("5555-6666-7777-8888".into()));
                store
                    .overlay
                    .set(Some(crate::state::ActiveOverlay::NotebookSecurity));
                store.close_overlay();
                assert!(
                    !nb.change_pw_expanded.get_untracked(),
                    "close_overlay() closing NotebookSecurity must reset change_pw_expanded"
                );
                assert!(
                    nb.pending_recovery_code.with_untracked(Option::is_none),
                    "close_overlay() closing NotebookSecurity must clear pending_recovery_code"
                );
                assert!(
                    !nb.security_confirm_uncopied_close_open.get_untracked()
                        && !nb.security_confirm_regen_open.get_untracked()
                        && !nb.security_recovery_copied.get_untracked(),
                    "W6-02: close_overlay() must reset all NotebookSecurity confirm/copied flags"
                );

                // 7c. H5 + M1: create_encrypted_note_in_channel ignores stale channel-A scope_filter,
                //     and normal unlocked notes keep unlocked_in_session == false.
                nb.vault_stage
                    .set(crate::notebook_state::NotebookVaultStage::Unlocked);
                let ch_a = uuid::Uuid::new_v4();
                let ch_b = uuid::Uuid::new_v4();
                nb.scope_filter
                    .set(crate::notebook_state::NotebookScopeFilter::Channel(ch_a));
                crate::notebook_api::create_encrypted_note_in_channel(store, "meeting", ch_b);
                let created_b_id = nb
                    .active_note_id
                    .get_untracked()
                    .expect("created ch B note");
                let created_b = nb.find_any_note(created_b_id).expect("ch B note in store");
                assert_eq!(
                    created_b.channel_id,
                    Some(ch_b),
                    "H5: channel panel create must target explicit ch_b, not stale scope_filter ch_a"
                );
                assert!(
                    !created_b.is_locked && !created_b.unlocked_in_session,
                    "M1: ordinary unlocked notes must NOT set unlocked_in_session = true"
                );

                // 7d. H3: lock_vault_now flushes latest debounced edit into raw_encrypted_notes
                //     BEFORE wiping plaintext & DEK from RAM.
                let saved_secret_before_lock =
                    nb.secrets.with(|s| s.clone()).expect("unlocked secrets");
                let owner_uid_for_check = created_b.owner_id;
                let edited_title = "Edited Right Before Instant Lock";
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == created_b_id) {
                        n.payload.title = edited_title.to_string();
                    }
                });
                crate::notebook_api::schedule_note_save(store, created_b_id);

                // 7e. H2: persisted NotebookOfflineQueue round-trip survives across restart/switch
                let q_uid = uuid::Uuid::new_v4();
                let q_ws = uuid::Uuid::new_v4();
                let q_note = uuid::Uuid::new_v4();
                let q_del = uuid::Uuid::new_v4();
                let q_folder = uuid::Uuid::new_v4();
                let mut q_out = crate::notebook_state::NotebookOfflineQueue::default();
                q_out.pending_note_creates.insert(q_note);
                q_out.pending_note_deletes.insert(q_del);
                q_out.pending_folder_creates.insert(q_folder);
                crate::notebook_state::save_persisted_notebook_offline_queue(
                    q_uid,
                    "https://api.oarchat.test",
                    q_ws,
                    &q_out,
                );
                let q_loaded = crate::notebook_state::load_persisted_notebook_offline_queue(
                    q_uid,
                    "https://api.oarchat.test",
                    q_ws,
                );
                assert!(q_loaded.pending_note_creates.contains(&q_note));
                assert!(q_loaded.pending_note_deletes.contains(&q_del));
                assert!(q_loaded.pending_folder_creates.contains(&q_folder));
                crate::notebook_state::clear_persisted_notebook_offline_queues_for_account(
                    q_uid,
                    "https://api.oarchat.test",
                );
                let q_after_clear = crate::notebook_state::load_persisted_notebook_offline_queue(
                    q_uid,
                    "https://api.oarchat.test",
                    q_ws,
                );
                assert!(q_after_clear.is_empty());

                // 7f. #3: immediate relock_single_note flushes latest edit BEFORE wiping RAM/DEK
                let secret_id = nb
                    .notes
                    .with_untracked(|all| all.iter().find(|n| n.is_locked).map(|n| n.id))
                    .expect("demo locked note");
                let sec_for_relock = nb.secrets.with(|s| s.clone()).expect("unlocked secrets");
                let relock_title = "Saved Right Before Single Relock";
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == secret_id) {
                        n.unlocked_in_session = true;
                        n.dek = Some([0x77u8; 32]);
                        n.payload.title = relock_title.to_string();
                    }
                });
                let secret_owner = nb.find_any_note(secret_id).unwrap().owner_id;
                // Seed owner envelope in raw_encrypted_notes matching dek `[0x77; 32]` so
                // decrypt_note_payload can verify the flushed snapshot after relock.
                let secret_snap = nb.find_any_note(secret_id).unwrap();
                let sctx = oarchat_core::NoteCryptoContext {
                    workspace_id: secret_snap.workspace_id,
                    note_id: secret_snap.id,
                    owner_id: secret_owner,
                    scope: &secret_snap.scope,
                    channel_id: secret_snap.channel_id,
                    key_epoch: secret_snap.key_epoch,
                    is_locked: secret_snap.is_locked,
                };
                let seeded_enc = oarchat_core::notebook_crypto::encrypt_note_payload_with_dek(
                    &oarchat_core::NotePlaintextPayload {
                        title: "Old Title".into(),
                        tags: vec![],
                        blocks: vec![],
                    },
                    [0x77u8; 32],
                    &sctx,
                    &sec_for_relock,
                    &[],
                )
                .expect("seed encrypted single-locked note");
                nb.raw_encrypted_notes.with(|all| {
                    if let Some(r) = all.iter_mut().find(|x| x.id == secret_id) {
                        r.ciphertext_b64 = seeded_enc.ciphertext_b64.clone();
                        r.ciphertext_nonce_b64 = seeded_enc.ciphertext_nonce_b64.clone();
                        r.envelope = seeded_enc.envelopes.first().cloned();
                    }
                });
                crate::notebook_api::schedule_note_save(store, secret_id);
                crate::notebook_api::relock_single_note(store, secret_id);
                assert!(
                    nb.find_any_note(secret_id)
                        .is_some_and(|n| n.is_locked_hidden() && n.dek.is_none()),
                    "#3: relock_single_note must still wipe plaintext and DEK"
                );
                let relocked_raw = nb
                    .raw_encrypted_notes
                    .with(|all| all.iter().find(|r| r.id == secret_id).cloned())
                    .expect("#3: raw encrypted snapshot must exist after relock");
                let (dec_relocked, _) = oarchat_core::notebook_crypto::decrypt_note_payload(
                    &relocked_raw,
                    &sec_for_relock,
                    secret_owner,
                )
                .expect("#3: flushed single-locked ciphertext must decrypt cleanly");
                assert_eq!(
                    dec_relocked.title, relock_title,
                    "#3: immediate relock_single_note must persist latest edited content"
                );

                // 7g. #7: non-owner cannot move another user's note to trash
                let foreign_uid = uuid::Uuid::new_v4();
                let prev_uid = store.current_user_id.get_untracked();
                store.current_user_id.set(Some(foreign_uid));
                crate::notebook_api::move_note_to_trash(store, created_b_id);
                assert!(
                    nb.find_any_note(created_b_id)
                        .is_some_and(|n| !n.is_trashed()),
                    "#7: non-owner must not be able to trash another owner's note"
                );
                store.current_user_id.set(prev_uid);

                // 8. lock_vault_now clears parsed_markdown_cache, resets scope_filter & busy,
                //    clears in_flight_shares, flushes debounced edits to raw_encrypted_notes (H3),
                //    and PRESERVES pending_offline_creates / pending_offline_saves across locked reconnect (#1).
                let offline_new_id = uuid::Uuid::new_v4();
                let offline_save_id = uuid::Uuid::new_v4();
                nb.pending_offline_creates.with(|s| {
                    s.insert(offline_new_id);
                });
                nb.pending_offline_saves.with(|s| {
                    s.insert(offline_save_id);
                });
                nb.in_flight_shares.with(|s| {
                    s.insert(first_id);
                });
                nb.busy.set(true);
                let cache_key2 = ClientStore::markdown_content_key("vault secret body");
                store.parsed_markdown_cache.insert(cache_key2, entry, 64);
                nb.record_notebook_md_cache_key(first_id, cache_key2);
                nb.scope_filter
                    .set(crate::notebook_state::NotebookScopeFilter::Starred);
                crate::notebook_api::lock_vault_now(store);
                // #1: Calling flush_pending_offline_saves while locked (e.g. WS reconnect)
                //     MUST NOT delete pending_offline_saves or pending_offline_creates!
                let prev_live_for_lock_flush = store.live_mode.get_untracked();
                let prev_tok_for_lock_flush = store.access_token.get_untracked();
                store.live_mode.set(true);
                store.access_token.set(Some("fake-token".into()));
                crate::notebook_api::flush_pending_offline_saves(store);
                assert!(
                    nb.pending_offline_saves
                        .with(|s| s.contains(&offline_save_id)),
                    "#1: locked WS reconnect flush must NEVER delete pending_offline_saves"
                );
                assert!(
                    nb.pending_offline_creates
                        .with(|s| s.contains(&offline_new_id)),
                    "#1: locked WS reconnect flush must NEVER delete pending_offline_creates"
                );
                store.live_mode.set(prev_live_for_lock_flush);
                store.access_token.set(prev_tok_for_lock_flush);
                let raw_after_lock = nb
                    .raw_encrypted_notes
                    .with(|all| all.iter().find(|r| r.id == created_b_id).cloned())
                    .expect("H3: raw encrypted snapshot must exist after instant lock");
                let (dec_after_lock, _) = oarchat_core::notebook_crypto::decrypt_note_payload(
                    &raw_after_lock,
                    &saved_secret_before_lock,
                    owner_uid_for_check,
                )
                .expect("H3: flushed ciphertext must decrypt cleanly");
                assert_eq!(
                    dec_after_lock.title, edited_title,
                    "H3: instant lock must flush latest debounced edit before wiping RAM"
                );
                assert!(
                    !store.parsed_markdown_cache.contains_key(&cache_key2),
                    "lock_vault_now must evict all notebook parsed_markdown_cache entries"
                );
                assert_eq!(
                    nb.scope_filter.get_untracked(),
                    crate::notebook_state::NotebookScopeFilter::All,
                    "wipe_decrypted_memory must reset scope_filter to All"
                );
                assert!(
                    !nb.busy.get_untracked(),
                    "wipe_decrypted_memory must reset stuck busy flag to false"
                );
                assert!(
                    nb.in_flight_shares.with(|s| s.is_empty()),
                    "wipe_decrypted_memory must clear in_flight_shares"
                );
                assert!(
                    nb.pending_offline_creates
                        .with(|s| s.contains(&offline_new_id)),
                    "auto-lock/lock_vault_now must preserve pending_offline_creates"
                );
                // P2: reset_notebook_vault must clear pending_offline_creates
                crate::notebook_api::reset_notebook_vault(store);
                assert!(
                    nb.pending_offline_creates.with(|s| s.is_empty()),
                    "reset_notebook_vault must clear pending_offline_creates"
                );
                nb.pending_offline_creates.with(|s| {
                    s.insert(offline_new_id);
                });
                nb.reset_for_logout();
                assert!(
                    nb.pending_offline_creates.with(|s| s.is_empty()),
                    "reset_for_logout must clear pending_offline_creates"
                );

                view().test_id("nb-round2-state-ok").size_full()
            }

            let mut cfg = EngineConfig::new(windowed_root::<Round2StateFixture>());
            cfg.viewport = Size::new(Points(800.0), Points(600.0));
            let mut app = Headless::start(cfg).expect("start Round2StateFixture");
            app.wait_for("id:nb-round2-state-ok")
                .expect("round 2 state assertions passed");
        }

        // Part B: 760pt Windows/Linux desktop topbar zero-overflow & right-edge alignment
        // (window caption controls live in the dedicated 32pt desktop-window-titlebar above
        // the Floating Island, so the notebook topbar must NOT waste 138px of dead right void),
        // and directory drawer closes on Escape.
        {
            #[component]
            fn Win760TopbarAndDrawerFixture() -> impl IntoElement {
                let store = ClientStore::init_with_fixture(Some("desktop_light"));
                store.viewport.set(oarchat_ui::ViewportProfile {
                    width: 760.0,
                    is_touch: false,
                    text_scale: 1.0,
                    reduce_motion: true,
                    chrome: oarchat_ui::WindowChromeInsets {
                        titlebar_height: 32.0,
                        top_leading_inset: 0.0,
                        top_trailing_inset: 138.0,
                        controls_side: oarchat_ui::WindowControlsSide::Trailing,
                        ..Default::default()
                    },
                });
                store.viewport_height.set(700.0);
                view()
                    .size_full()
                    .child(crate::notebook_view::notebook_pane_view(store))
            }

            let mut cfg = EngineConfig::new(windowed_root::<Win760TopbarAndDrawerFixture>());
            cfg.viewport = Size::new(Points(760.0), Points(700.0));
            let mut app = Headless::start(cfg).expect("start Win760TopbarAndDrawerFixture");
            app.wait_for("id:nb-ed-more-btn")
                .expect("desktop editor topbar rendered at 760pt");
            let more_b = app
                .screen()
                .layout("id:nb-ed-more-btn")
                .unwrap()
                .expect("nb-ed-more-btn bounds")
                .bounds;
            let more_right = more_b.origin.x.0 + more_b.size.width.0;
            assert!(
                (760.0 - 40.0..=760.5).contains(&more_right),
                "at 760pt Windows/Linux, topbar actions must align near the right edge without a 138px dead void (got {more_b:?})"
            );

            // Open directory drawer and verify Escape dismisses it
            app.wait_for("id:nb-dir-drawer-btn")
                .expect("drawer toggle visible below 900pt");
            app.press("id:nb-dir-drawer-btn").expect("open dir drawer");
            app.wait_for("id:nb-dir-drawer-backdrop")
                .expect("dir drawer opened");
            app.press_key("Escape").expect("press Escape");
            app.wait_for_gone(
                "id:nb-dir-drawer-backdrop",
                std::time::Duration::from_secs(2),
            )
            .expect("Escape must close notebook directory drawer");
        }

        // Part C: Foldable BookVertical posture routes Notebook right pane to compact shell
        // instead of squishing the desktop 2-pane layout into ~62px.
        {
            #[component]
            fn BookVerticalFixture() -> impl IntoElement {
                let store = ClientStore::init_with_fixture(Some("desktop_light"));
                store.viewport.set(oarchat_ui::ViewportProfile {
                    width: 840.0,
                    is_touch: true,
                    text_scale: 1.0,
                    reduce_motion: true,
                    ..Default::default()
                });
                store.fold_geometry.set(oarchat_ui::FoldGeometry {
                    posture: oarchat_ui::FoldPosture::BookVertical {
                        hinge_left: 416.0,
                        hinge_right: 424.0,
                    },
                    ..Default::default()
                });
                store.viewport_height.set(700.0);
                view()
                    .w(px(416.0))
                    .h(px(700.0))
                    .child(crate::notebook_view::notebook_pane_view(store))
            }

            let mut cfg = EngineConfig::new(windowed_root::<BookVerticalFixture>());
            cfg.viewport = Size::new(Points(416.0), Points(700.0));
            let mut app = Headless::start(cfg).expect("start BookVerticalFixture");
            app.wait_for("id:nb-mobile-new-btn")
                .expect("BookVertical right pane (~416pt) must use compact notebook shell");
        }
    }

    #[test]
    fn wave2_notebook_sync_state_and_conflict_regressions() {
        use oarchat_core::{NoteBlock, NoteImageItem};
        use uuid::Uuid;

        #[component]
        fn Wave2StateFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let nb = store.notebook;
            let ws_id = store.active_workspace_id.get_untracked();

            // 1. #013: Conflict copy image preserves `owner_note_id` and never hijacks original
            // note's blob crypto context even if conflict copy precedes original in `nb.notes`.
            let orig_note_id = nb.notes.with_untracked(|all| all[0].id);
            let conflict_note_id = Uuid::new_v4();
            let shared_blob_id = Uuid::new_v4();
            let orig_img = NoteImageItem {
                id: "im-orig".into(),
                blob_id: shared_blob_id,
                thumb_blob_id: None,
                nonce_b64: "n".into(),
                thumb_nonce_b64: None,
                dek_b64: "k".into(),
                caption: "orig.png".into(),
                width: 400,
                height: 300,
                size_bytes: 1024,
                mime: "image/png".into(),
                local_preview_b64: None,
                owner_note_id: None,
            };
            let mut conflict_img = orig_img.clone();
            conflict_img.owner_note_id = Some(orig_note_id);
            let mut conflict_note = nb.find_any_note(orig_note_id).expect("orig note");
            conflict_note.id = conflict_note_id;
            conflict_note.payload.title = "Conflict Copy".into();
            conflict_note.payload.blocks = vec![NoteBlock::Images {
                id: "b-img-conflict".into(),
                layout: "single".into(),
                items: vec![conflict_img.clone()],
            }];
            nb.notes.update(|all| {
                if let Some(orig) = all.iter_mut().find(|n| n.id == orig_note_id) {
                    orig.payload.blocks.push(NoteBlock::Images {
                        id: "b-img-orig".into(),
                        layout: "single".into(),
                        items: vec![orig_img.clone()],
                    });
                }
                // Insert conflict copy BEFORE original to prove scan skips copies.
                all.insert(0, conflict_note);
            });
            let ctx_from_copy = crate::notebook_api::resolve_blob_owner_context_for_item(
                store,
                Some(&conflict_img),
                shared_blob_id,
                "original",
            );
            assert_eq!(
                ctx_from_copy.note_id, orig_note_id,
                "explicit owner_note_id on conflict copy image must bind AAD to original note"
            );
            let ctx_from_scan = crate::notebook_api::resolve_blob_owner_context_for_item(
                store,
                None,
                shared_blob_id,
                "original",
            );
            assert_eq!(
                ctx_from_scan.note_id, orig_note_id,
                "blob owner scan must prefer true original note over preceding conflict copy"
            );

            // 2. #054 & #028: Deleting a non-active note leaves active_note_id & md_source_draft
            // untouched; WS note deletion of active note cleans queues and selects filtered fallback.
            nb.active_note_id.set(Some(orig_note_id));
            nb.md_source_draft.set("KEEP_MY_DRAFT".into());
            nb.pending_offline_saves.with(|s| {
                s.insert(conflict_note_id);
            });
            crate::notebook_api::handle_ws_note_deleted(store, ws_id, conflict_note_id);
            assert_eq!(
                nb.active_note_id.get_untracked(),
                Some(orig_note_id),
                "deleting non-active note must NOT disrupt active_note_id"
            );
            assert_eq!(
                nb.md_source_draft.get_untracked(),
                "KEEP_MY_DRAFT",
                "deleting non-active note must NOT overwrite md_source_draft"
            );
            assert!(
                !nb.pending_offline_saves
                    .with(|s| s.contains(&conflict_note_id)),
                "handle_ws_note_deleted must purge deleted note from offline queues"
            );

            // 3. #093: Markdown cache eviction increments md_evict_gen monotonically.
            let g0 = nb.current_md_evict_gen();
            nb.evict_note_markdown_cache(orig_note_id);
            let g1 = nb.current_md_evict_gen();
            assert!(g1 > g0, "evict_note_markdown_cache must bump md_evict_gen");
            nb.evict_all_notebook_markdown_cache();
            let g2 = nb.current_md_evict_gen();
            assert!(
                g2 > g1,
                "evict_all_notebook_markdown_cache must bump md_evict_gen"
            );

            // 4. #063: wipe_decrypted_memory, reset_for_workspace_switch, and reset_for_logout
            // clear all Wave 2 tracked UI/sync fields.
            nb.change_pw_expanded.set(true);
            nb.share_selected_channel_id.set(Some(Uuid::new_v4()));
            nb.pw_input.set("secret-pw".into());
            nb.folder_editor_name.set("Work".into());
            nb.focus_mode.set(true);
            nb.in_flight_trash_ops.with(|s| {
                s.insert(orig_note_id);
            });
            nb.in_flight_note_folder_moves.with(|m| {
                m.insert(orig_note_id, 1);
            });
            nb.in_flight_saves.with(|m| {
                m.insert(orig_note_id, (1, Uuid::new_v4()));
            });
            nb.lock_flushed_while_saving.with(|m| {
                let n = nb.find_any_note(orig_note_id).expect("orig note");
                let dto = oarchat_protocol::NotebookNoteDto {
                    id: n.id,
                    workspace_id: n.workspace_id,
                    owner_id: n.owner_id,
                    scope: n.scope.as_str().to_string(),
                    channel_id: n.channel_id,
                    archived_channel_id: n.archived_channel_id,
                    folder_id: n.folder_id,
                    is_pinned: n.is_pinned,
                    is_starred: n.is_starred,
                    is_locked: n.is_locked,
                    key_epoch: n.key_epoch,
                    cipher_alg: "xchacha20poly1305".to_string(),
                    ciphertext_b64: "ct".to_string(),
                    ciphertext_nonce_b64: "nonce".to_string(),
                    content_size_bytes: 2,
                    version: 9,
                    trashed_at: n.trashed_at,
                    created_at: n.created_at,
                    updated_at: n.updated_at,
                    envelope: None,
                    member_count: n.member_count,
                };
                m.insert(orig_note_id, dto);
            });

            nb.wipe_decrypted_memory(crate::notebook_state::NotebookVaultStage::NewDeviceUnlock);
            assert!(!nb.change_pw_expanded.get_untracked());
            assert!(nb.share_selected_channel_id.get_untracked().is_none());
            // W2b-12 / W2b-F1 / W2b-F2: lock_flushed_while_saving and in_flight_saves
            // survive lock/workspace-switch so in-flight PATCHes preserve newer snapshots
            // and serialize against rapid unlock/resave until logout.
            assert!(
                nb.lock_flushed_while_saving
                    .with(|m| m.contains_key(&orig_note_id))
            );
            assert!(nb.in_flight_saves.with(|m| m.contains_key(&orig_note_id)));

            nb.pw_input.set("secret-pw-2".into());
            nb.folder_editor_name.set("Personal".into());
            nb.change_pw_expanded.set(true);
            nb.share_selected_channel_id.set(Some(Uuid::new_v4()));
            nb.reset_for_workspace_switch();
            assert!(nb.pw_input.get_untracked().is_empty());
            assert!(nb.folder_editor_name.get_untracked().is_empty());
            assert!(!nb.change_pw_expanded.get_untracked());
            assert!(nb.share_selected_channel_id.get_untracked().is_none());
            assert!(nb.in_flight_trash_ops.with(|s| s.is_empty()));
            assert!(nb.in_flight_note_folder_moves.with(|m| m.is_empty()));
            assert!(
                nb.lock_flushed_while_saving
                    .with(|m| m.contains_key(&orig_note_id))
            );
            assert!(nb.in_flight_saves.with(|m| m.contains_key(&orig_note_id)));

            nb.focus_mode.set(true);
            nb.reset_for_logout();
            assert!(!nb.focus_mode.get_untracked());
            assert!(nb.lock_flushed_while_saving.with(|m| m.is_empty()));
            assert!(nb.in_flight_saves.with(|m| m.is_empty()));

            view().test_id("wave2-state-ok").size_full()
        }

        let cfg = EngineConfig::new(windowed_root::<Wave2StateFixture>());
        let mut app = Headless::start(cfg).expect("start Wave2StateFixture");
        app.wait_for("id:wave2-state-ok")
            .expect("Wave 2 state, conflict, and eviction regressions must pass");
    }

    #[test]
    fn wave2b_conflict_blob_reauth_folder_and_last_note_delete_regressions() {
        use oarchat_core::{NoteBlock, NoteImageItem};
        use uuid::Uuid;

        #[component]
        fn Wave2bFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let nb = store.notebook;
            let ws_id = store.active_workspace_id.get_untracked();
            let uid = Uuid::new_v4();
            store.current_user_id.set(Some(uid));
            store
                .api_base_url
                .set("https://api.example.test".to_string());

            // 1. W2b-01: upload path helper returns relative path (never full URL).
            let bid = Uuid::new_v4();
            let upload_path = crate::notebook_api::notebook_blob_content_upload_path(bid);
            assert!(
                upload_path.starts_with("/v1/notebooks/blobs/")
                    && upload_path.ends_with("/content")
                    && !upload_path.contains("://"),
                "put_authed_bytes_with_refresh expects relative path, got {upload_path}"
            );

            // 2. W2b-10: Removing a borrowed conflict-copy image (`owner_note_id != note_id`)
            // MUST NOT enqueue the original note's blob into `pending_blob_deletes`.
            let orig_note_id = nb.notes.with_untracked(|all| all[0].id);
            let conflict_note_id = Uuid::new_v4();
            let orig_blob_id = Uuid::new_v4();
            let orig_thumb_id = Uuid::new_v4();
            let mut conflict_note = nb.find_any_note(orig_note_id).expect("orig note");
            conflict_note.id = conflict_note_id;
            conflict_note.payload.title = "Conflict Copy Image Test".into();
            conflict_note.payload.blocks = vec![NoteBlock::Images {
                id: "blk-borrowed-img".into(),
                layout: "single".into(),
                items: vec![NoteImageItem {
                    id: "im-borrowed".into(),
                    blob_id: orig_blob_id,
                    thumb_blob_id: Some(orig_thumb_id),
                    nonce_b64: "n".into(),
                    thumb_nonce_b64: Some("tn".into()),
                    dek_b64: "k".into(),
                    caption: "shared.png".into(),
                    width: 400,
                    height: 300,
                    size_bytes: 1024,
                    mime: "image/png".into(),
                    local_preview_b64: None,
                    owner_note_id: Some(orig_note_id),
                }],
            }];
            nb.notes.update(|all| all.push(conflict_note));
            store.live_mode.set(true);
            crate::notebook_api::remove_image_from_block(
                store,
                conflict_note_id,
                "blk-borrowed-img",
                "im-borrowed",
            );
            assert!(
                nb.pending_blob_deletes
                    .with(|m| m.get(&conflict_note_id).is_none_or(Vec::is_empty)),
                "removing un-reencrypted conflict-copy image must NOT schedule remote DELETE of original note's blob"
            );

            // 3. W2b-07 / W2b-18: Chained offline note folder moves record initial original
            // folder in `pending_note_folder_move_prev` so permanent error rolls back to original.
            let folder_a = Uuid::new_v4();
            let folder_b = Uuid::new_v4();
            let folder_c = Uuid::new_v4();
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == orig_note_id) {
                    n.folder_id = Some(folder_a);
                }
            });
            nb.pending_folder_creates.with(|s| {
                s.insert(folder_b);
                s.insert(folder_c);
            });
            crate::notebook_api::move_note_to_folder(store, orig_note_id, Some(folder_b));
            crate::notebook_api::move_note_to_folder(store, orig_note_id, Some(folder_c));
            assert_eq!(
                nb.pending_note_folder_move_prev
                    .with(|m| m.get(&orig_note_id).copied()),
                Some(Some(folder_a)),
                "chained queued moves must retain original pre-move folder_a for rollback"
            );
            assert_eq!(
                nb.pending_note_folder_moves
                    .with(|m| m.get(&orig_note_id).copied()),
                Some(Some(folder_c))
            );
            // Reset folder_id back to None for subsequent checks.
            nb.pending_folder_creates.with(|s| s.clear());
            nb.pending_note_folder_moves.with(|m| m.clear());
            nb.pending_note_folder_move_prev.with(|m| m.clear());

            // 4. W2b-22: Deleting the LAST visible active note in a filtered scope MUST
            // clear `md_source_draft`, `md_source_dirty_note`, and `md_preserved_images`.
            let sole_folder = Uuid::new_v4();
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == conflict_note_id) {
                    n.folder_id = Some(sole_folder);
                }
            });
            nb.scope_filter
                .set(crate::notebook_state::NotebookScopeFilter::Folder(
                    sole_folder,
                ));
            nb.active_note_id.set(Some(conflict_note_id));
            nb.md_source_draft.set("SENSITIVE_LAST_NOTE_MD".into());
            nb.md_source_dirty_note.replace(Some(conflict_note_id));
            nb.md_preserved_images.with(|m| {
                m.insert(
                    "im-secret".into(),
                    NoteImageItem {
                        id: "im-secret".into(),
                        blob_id: Uuid::new_v4(),
                        thumb_blob_id: None,
                        nonce_b64: "n".into(),
                        thumb_nonce_b64: None,
                        dek_b64: "TOP_SECRET_DEK".into(),
                        caption: String::new(),
                        width: 10,
                        height: 10,
                        size_bytes: 10,
                        mime: "image/png".into(),
                        local_preview_b64: None,
                        owner_note_id: None,
                    },
                );
            });
            // First verify S5B-4: a remote WS delete arriving while the note is
            // locally dirty (with an unlocked vault) rescues unsynced edits into
            // a local Conflict Copy instead of silently destroying them.
            crate::notebook_api::handle_ws_note_deleted(store, ws_id, conflict_note_id);
            let rescued_id = nb
                .active_note_id
                .get_untracked()
                .expect("S5B-4: remote WS delete on dirty unlocked note must fork a Conflict Copy");
            assert_ne!(
                rescued_id, conflict_note_id,
                "S5B-4: rescued Conflict Copy must have a new note ID while original tombstone is removed"
            );
            assert!(
                nb.find_any_note(conflict_note_id).is_none(),
                "original deleted note must be removed after Conflict Copy fork"
            );

            // Now simulate a local user deletion of the sole remaining note in
            // `sole_folder` (`pending_offline_deletes` contains `rescued_id`):
            // WS tombstone MUST remove the last visible note and clear
            // `md_source_draft`, `md_source_dirty_note`, and `md_preserved_images` (W2b-22).
            nb.md_source_draft.set("SENSITIVE_LAST_NOTE_MD".into());
            nb.md_source_dirty_note.replace(Some(rescued_id));
            nb.md_preserved_images.with(|m| {
                m.insert(
                    "im-secret-2".into(),
                    NoteImageItem {
                        id: "im-secret-2".into(),
                        blob_id: Uuid::new_v4(),
                        thumb_blob_id: None,
                        nonce_b64: "n".into(),
                        thumb_nonce_b64: None,
                        dek_b64: "TOP_SECRET_DEK".into(),
                        caption: String::new(),
                        width: 10,
                        height: 10,
                        size_bytes: 10,
                        mime: "image/png".into(),
                        local_preview_b64: None,
                        owner_note_id: None,
                    },
                );
            });
            nb.pending_offline_deletes.with(|s| {
                s.insert(rescued_id);
            });
            crate::notebook_api::handle_ws_note_deleted(store, ws_id, rescued_id);
            assert!(nb.active_note_id.get_untracked().is_none());
            assert!(
                nb.md_source_draft.get_untracked().is_empty(),
                "deleting last visible active note must clear md_source_draft"
            );
            assert!(nb.md_source_dirty_note.get().is_none());
            assert!(nb.md_preserved_images.with(|m| m.is_empty()));

            // 5. W2b-15: `flush_dirty_notes_for_reauth` encrypts dirty note, persists
            // offline queue, and returns DTOs for post-bump_session_generation upsert.
            nb.scope_filter
                .set(crate::notebook_state::NotebookScopeFilter::All);
            nb.active_note_id.set(Some(orig_note_id));
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == orig_note_id) {
                    n.dek = Some([0x42u8; 32]);
                    n.payload.title = "Dirty Reauth Title".into();
                }
            });
            nb.save_debounce_gen.with(|m| {
                m.insert(orig_note_id, 7);
            });
            let reauth_dtos = crate::notebook_api::flush_dirty_notes_for_reauth(store);
            assert_eq!(reauth_dtos.len(), 1);
            assert_eq!(reauth_dtos[0].id, orig_note_id);
            let persisted_q = crate::notebook_state::load_persisted_notebook_offline_queue(
                uid,
                "https://api.example.test",
                ws_id,
            );
            assert!(
                persisted_q.pending_note_saves.contains(&orig_note_id),
                "reauth flush must persist pending_note_saves into durable offline queue"
            );
            // Clean up test storage key.
            crate::notebook_state::clear_persisted_notebook_offline_queues_for_account(
                uid,
                "https://api.example.test",
            );

            view().test_id("wave2b-ok").size_full()
        }

        let cfg = EngineConfig::new(windowed_root::<Wave2bFixture>());
        let mut app = Headless::start(cfg).expect("start Wave2bFixture");
        app.wait_for("id:wave2b-ok")
            .expect("all Wave 2b regressions must pass");
    }

    #[test]
    fn wave3_vault_media_editor_and_w2b_followup_regressions() {
        use oarchat_core::{NoteBlock, NoteImageItem};
        use uuid::Uuid;

        #[component]
        fn Wave3Fixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let nb = store.notebook;

            // 1. #008: safe_notebook_local_preview_uri blocks external URLs, file://, SVG,
            // and ignores all previews in live mode; allows valid raster PNG data URI in offline/demo mode.
            let valid_png_b64 = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
            assert!(
                crate::notebook_api::safe_notebook_local_preview_uri(true, Some(valid_png_b64))
                    .is_none(),
                "live mode must ignore untrusted local_preview_b64"
            );
            assert!(
                crate::notebook_api::safe_notebook_local_preview_uri(false, Some(valid_png_b64))
                    .is_some(),
                "offline/demo mode must accept magic-byte-verified PNG data URI"
            );
            for bad in [
                "https://attacker.example/pixel.png",
                "http://127.0.0.1:8080/internal",
                "file:///etc/passwd",
                "data:image/svg+xml;base64,PHN2Zy8+",
                "data:image/png;base64,not-a-png-header",
            ] {
                assert!(
                    crate::notebook_api::safe_notebook_local_preview_uri(false, Some(bad))
                        .is_none(),
                    "must reject unsafe preview URI: {bad}"
                );
            }

            // 2. #049: safe_notebook_image_filename never panics on multi-byte UTF-8 item.id.
            let bid = Uuid::parse_str("12345678-1234-4123-8123-123456789abc").unwrap();
            assert_eq!(
                crate::notebook_api::safe_notebook_image_filename("", "图片_12345", bid),
                "oarchat-image-_12345.png"
            );
            assert_eq!(
                crate::notebook_api::safe_notebook_image_filename("", "图片图片图片", bid),
                "oarchat-image-12345678.png"
            );
            assert_eq!(
                crate::notebook_api::safe_notebook_image_filename("a/b:c", "x", bid),
                "a-b-c.png"
            );

            // 3. #044: block_editable_text returns only body text for titled Callout,
            // so selection slicing operates on body UTF-16 offsets instead of title text.
            let callout = NoteBlock::Callout {
                id: "cal-1".into(),
                tone: "info".into(),
                title: "Callout Header".into(),
                text: "Body target text".into(),
            };
            assert_eq!(
                crate::notebook_api::block_editable_text(&callout),
                Some("Body target text")
            );
            let note_id = nb.notes.with_untracked(|all| all[0].id);
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                    n.payload.blocks = vec![callout.clone()];
                }
            });
            nb.block_selections.with(|m| {
                m.insert("cal-1".into(), (5, 11));
            });
            let (sel_s, sel_e, sel_text) =
                crate::notebook_api::resolve_block_selection(nb, note_id, "cal-1");
            assert_eq!((sel_s, sel_e, sel_text.as_str()), (5, 11, "target"));

            // 4. #095: apply_inline_markdown_format returns false on out-of-range UTF-16
            // selection and does not schedule save or mutate note.
            nb.save_debounce_gen.with(|m| m.clear());
            let applied = crate::notebook_api::apply_inline_markdown_format(
                store, note_id, "cal-1", 999, 1005, "bold",
            );
            assert!(!applied, "out-of-range selection must not report applied");
            assert!(
                nb.save_debounce_gen.with(|m| !m.contains_key(&note_id)),
                "no-op inline format must not schedule a save"
            );

            // 5. #048: remove_image_from_block in MarkdownSource mode updates md_source_draft
            // so removed e2ee:// image syntax does not linger and degrade into plain text.
            let img_blob = Uuid::new_v4();
            let img_item = NoteImageItem {
                id: "im-md-rm".into(),
                blob_id: img_blob,
                thumb_blob_id: None,
                nonce_b64: "n".into(),
                thumb_nonce_b64: None,
                dek_b64: "k".into(),
                caption: "photo".into(),
                width: 100,
                height: 100,
                size_bytes: 200,
                mime: "image/png".into(),
                local_preview_b64: None,
                owner_note_id: None,
            };
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                    n.payload.blocks = vec![
                        NoteBlock::Paragraph {
                            id: "p-1".into(),
                            text: "Keep me".into(),
                        },
                        NoteBlock::Images {
                            id: "imgb-rm".into(),
                            layout: "single".into(),
                            items: vec![img_item.clone()],
                        },
                    ];
                }
            });
            nb.active_note_id.set(Some(note_id));
            nb.editor_mode
                .set(crate::notebook_state::NotebookEditorMode::MarkdownSource);
            nb.sync_md_source_draft_for_active();
            assert!(
                nb.md_source_draft.get_untracked().contains("e2ee://"),
                "precondition: draft should contain image syntax"
            );
            crate::notebook_api::remove_image_from_block(store, note_id, "imgb-rm", "im-md-rm");
            assert!(
                !nb.md_source_draft.get_untracked().contains("e2ee://"),
                "removing image in MarkdownSource mode must refresh md_source_draft"
            );

            // 6. W2b-F4: direct online move (A -> B) records baseline A in
            // pending_note_folder_move_prev, and an immediate follow-up move (B -> C)
            // while in-flight preserves original baseline A rather than overwriting with B.
            let f_orig = Uuid::new_v4();
            let f_dest = Uuid::new_v4();
            let f_dest_2 = Uuid::new_v4();
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                    n.folder_id = Some(f_orig);
                }
            });
            nb.pending_note_folder_move_prev.with(|m| m.clear());
            nb.pending_folder_creates.with(|s| s.clear());
            nb.in_flight_folder_ops.with(|m| m.clear());
            nb.in_flight_note_folder_moves.with(|m| m.clear());
            store.live_mode.set(true);
            store.access_token.set(Some("test-tok".to_string()));
            store.api_base_url.set("http://127.0.0.1:1".to_string());
            crate::notebook_api::move_note_to_folder(store, note_id, Some(f_dest));
            assert_eq!(
                nb.pending_note_folder_move_prev
                    .with(|m| m.get(&note_id).copied()),
                Some(Some(f_orig)),
                "direct online move must record pre-move folder baseline in pending_note_folder_move_prev"
            );
            crate::notebook_api::move_note_to_folder(store, note_id, Some(f_dest_2));
            assert_eq!(
                nb.pending_note_folder_move_prev
                    .with(|m| m.get(&note_id).copied()),
                Some(Some(f_orig)),
                "follow-up queued move while direct move is in-flight must preserve original baseline A"
            );
            assert_eq!(
                nb.notes.with_untracked(|all| all
                    .iter()
                    .find(|n| n.id == note_id)
                    .unwrap()
                    .folder_id),
                Some(f_dest_2)
            );

            // 7. #018 & #020: vault_op_gen bumps on lock/reset; regenerate_recovery_code in
            // live_mode without access_token refuses demo fallback and sets error_text.
            let op_gen_0 = nb.vault_op_gen.get();
            store.live_mode.set(true);
            store.access_token.set(None);
            nb.pending_recovery_code.set(None);
            nb.error_text.set(None);
            let before_ver = nb.vault_dto.with(|v| v.as_ref().map(|d| d.vault_version));
            crate::notebook_api::regenerate_recovery_code(store);
            assert!(
                nb.pending_recovery_code.get_untracked().is_none(),
                "live mode without session must NOT generate fake demo recovery code"
            );
            assert!(
                nb.error_text.get_untracked().is_some(),
                "live mode without session must surface an error message"
            );
            assert_eq!(
                nb.vault_dto.with(|v| v.as_ref().map(|d| d.vault_version)),
                before_ver,
                "live mode without session must NOT bump vault_version"
            );
            crate::notebook_api::lock_vault_now(store);
            assert!(
                nb.vault_op_gen.get() > op_gen_0,
                "lock_vault_now must bump vault_op_gen to cancel in-flight vault ops"
            );
            // Bump session_generation so any background tasks spawned above exit cleanly before teardown.
            store.session_generation.update(|g| *g = g.wrapping_add(1));

            view().test_id("wave3-ok").size_full()
        }

        let cfg = EngineConfig::new(windowed_root::<Wave3Fixture>());
        let mut app = Headless::start(cfg).expect("start Wave3Fixture");
        app.wait_for("id:wave3-ok")
            .expect("all Wave 3 & W2b-followup regressions must pass");
    }

    #[test]
    fn wave4a_w3_followups_and_ui_menu_block_regressions() {
        use oarchat_core::{NoteBlock, NoteImageItem, NotePlaintextPayload};
        use uuid::Uuid;

        #[component]
        fn Wave4aFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let nb = store.notebook;
            let uid = Uuid::new_v4();
            let ws_a = Uuid::new_v4();
            let ws_b = Uuid::new_v4();
            store.current_user_id.set(Some(uid));
            store
                .api_base_url
                .set("https://api.wave4a.test".to_string());

            // 1. W3-F1: flush_dirty_notes_before_lock filters in_flight_saves by ws_id
            // and never wipes an unhydrated workspace's persisted offline queue.
            let stale_ws_a_note = Uuid::new_v4();
            let persisted_ws_b_note = Uuid::new_v4();
            let mut q_b = crate::notebook_state::NotebookOfflineQueue::default();
            q_b.pending_note_creates.insert(persisted_ws_b_note);
            crate::notebook_state::save_persisted_notebook_offline_queue(
                uid,
                "https://api.wave4a.test",
                ws_b,
                &q_b,
            );
            store.live_mode.set(true);
            store.active_workspace_id.set(ws_b);
            nb.hydrated_workspace.replace(None);
            nb.in_flight_saves.with(|m| {
                m.insert(stale_ws_a_note, (1, ws_a));
            });
            crate::notebook_api::flush_dirty_notes_before_lock(store);
            let reloaded_q_b = crate::notebook_state::load_persisted_notebook_offline_queue(
                uid,
                "https://api.wave4a.test",
                ws_b,
            );
            assert!(
                reloaded_q_b
                    .pending_note_creates
                    .contains(&persisted_ws_b_note),
                "W3-F1: unhydrated ws_b persisted offline queue must NOT be wiped by ws_a in_flight_saves"
            );
            crate::notebook_state::clear_persisted_notebook_offline_queues_for_account(
                uid,
                "https://api.wave4a.test",
            );
            store.live_mode.set(false);

            // 2. W3-F3: reset_for_workspace_switch does NOT bump vault_op_gen or clear
            // busy when a user-scoped vault op is running, but DOES clear busy and bump
            // unlock_gen for a workspace-scoped single-note unlock.
            let vgen_0 = nb.vault_op_gen.get();
            let ugen_0 = nb.unlock_gen.get();
            nb.single_note_unlock_busy.replace(false);
            nb.busy.set(true);
            nb.reset_for_workspace_switch();
            assert_eq!(
                nb.vault_op_gen.get(),
                vgen_0,
                "W3-F3: workspace switch must NOT bump user-scoped vault_op_gen"
            );
            assert!(
                nb.unlock_gen.get() > ugen_0,
                "W3-F3: workspace switch must bump unlock_gen"
            );
            assert!(
                nb.busy.get_untracked(),
                "W3-F3: workspace switch must NOT clobber busy for in-flight user-scoped vault ops"
            );
            nb.single_note_unlock_busy.replace(true);
            nb.reset_for_workspace_switch();
            assert!(
                !nb.busy.get_untracked(),
                "W3-F3: workspace switch must clear busy owned by single-note unlock"
            );

            // Re-seed demo notes after workspace switch tests.
            let active_ws = store.active_workspace_id.get_untracked();
            nb.seed_demo_vault_and_notes(active_ws, None, uid);
            let note_id = nb.notes.with_untracked(|all| all[0].id);
            let note_b_id = Uuid::new_v4();

            // 3. #023: cache_note_markdown_assets_for preserves cut image metadata on
            // same-note re-render, and clears it when switching to another note.
            let cut_img = NoteImageItem {
                id: "im-cut-keep".into(),
                blob_id: Uuid::new_v4(),
                thumb_blob_id: None,
                nonce_b64: "n".into(),
                thumb_nonce_b64: None,
                dek_b64: "KEEP_DEK".into(),
                caption: "cut.png".into(),
                width: 100,
                height: 100,
                size_bytes: 512,
                mime: "image/png".into(),
                local_preview_b64: None,
                owner_note_id: None,
            };
            let payload_with_img = NotePlaintextPayload {
                title: "A".into(),
                tags: Vec::new(),
                blocks: vec![NoteBlock::Images {
                    id: "imgb-orig".into(),
                    layout: "single".into(),
                    items: vec![cut_img.clone()],
                }],
            };
            let payload_after_cut = NotePlaintextPayload {
                title: "A".into(),
                tags: Vec::new(),
                blocks: vec![NoteBlock::Paragraph {
                    id: "p-1".into(),
                    text: "temp text".into(),
                }],
            };
            nb.cache_note_markdown_assets_for(note_id, &payload_with_img);
            nb.cache_note_markdown_assets_for(note_id, &payload_after_cut);
            assert!(
                nb.md_preserved_images
                    .with(|m| m.contains_key("im-cut-keep")),
                "#023: same-note re-render must preserve temporarily cut image metadata"
            );
            nb.cache_note_markdown_assets_for(note_b_id, &payload_after_cut);
            assert!(
                nb.md_preserved_images
                    .with(|m| !m.contains_key("im-cut-keep")),
                "#023: switching to another note must clear previous note's image metadata"
            );

            // 4. W3-F6: remove_image_from_block falls back to matching `im.id` when
            // MarkdownSource flush regenerates sequential `imgb_N` block IDs.
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                    n.payload = payload_with_img.clone();
                }
            });
            nb.active_note_id.set(Some(note_id));
            nb.editor_mode
                .set(crate::notebook_state::NotebookEditorMode::MarkdownSource);
            nb.sync_md_source_draft_for_active();
            // Mark draft dirty with an extra line above the image so flush rewrites block IDs.
            let dirty_md = format!("New heading line\n\n{}", nb.md_source_draft.get_untracked());
            nb.md_source_draft.set(dirty_md);
            nb.md_source_dirty_note.replace(Some(note_id));
            // Pass the old pre-flush block ID ("imgb-orig") which no longer exists after flush.
            crate::notebook_api::remove_image_from_block(
                store,
                note_id,
                "imgb-orig",
                "im-cut-keep",
            );
            assert!(
                nb.find_any_note(note_id)
                    .unwrap()
                    .payload
                    .blocks
                    .iter()
                    .all(|b| !matches!(b, NoteBlock::Images { .. })),
                "W3-F6: remove_image_from_block must still remove image after MarkdownSource flush rewrites block_id"
            );

            // 5. #021: TextField desktop context menu omits unconfirmed `nb-ctx-field-clear`
            // for MarkdownSource and Title, while keeping it for Search/TagDraft/QuickTodo.
            let has_clear_row = |fld: crate::notebook_state::NotebookTextFieldKind| -> bool {
                let ctx = crate::notebook_state::NotebookContextMenuState {
                    target: crate::notebook_state::NotebookContextTarget::TextField {
                        note_id: Some(note_id),
                        field: fld,
                        selection_start: 0,
                        selection_end: 0,
                        selected_text: String::new(),
                    },
                    client_x: 100.0,
                    client_y: 100.0,
                    is_mobile_sheet: false,
                };
                crate::notebook_context_menu::build_desktop_context_spec(store, &ctx, || {})
                    .is_some_and(|spec| {
                        spec.groups
                            .iter()
                            .any(|g| g.rows.iter().any(|r| r.id == "nb-ctx-field-clear"))
                    })
            };
            assert!(
                !has_clear_row(crate::notebook_state::NotebookTextFieldKind::MarkdownSource),
                "#021: MarkdownSource right-click must NOT expose unconfirmed direct Clear"
            );
            assert!(
                !has_clear_row(crate::notebook_state::NotebookTextFieldKind::Title),
                "#021: Title right-click must NOT expose unconfirmed direct Clear"
            );
            assert!(
                has_clear_row(crate::notebook_state::NotebookTextFieldKind::Search),
                "#021: transient Search input retains Clear"
            );
            assert!(
                has_clear_row(crate::notebook_state::NotebookTextFieldKind::TagDraft),
                "#021: transient TagDraft input retains Clear"
            );

            // 6. #056: open_context_menu for TagDraft preserves tag_editor_note_id & tag_draft_input.
            nb.tag_editor_note_id.set(Some(note_id));
            nb.tag_draft_input.set("draft-tag".into());
            nb.open_context_menu(
                crate::notebook_state::NotebookContextTarget::TextField {
                    note_id: Some(note_id),
                    field: crate::notebook_state::NotebookTextFieldKind::TagDraft,
                    selection_start: 0,
                    selection_end: 0,
                    selected_text: String::new(),
                },
                100.0,
                100.0,
                false,
            );
            assert_eq!(nb.tag_editor_note_id.get_untracked(), Some(note_id));
            assert_eq!(nb.tag_draft_input.get_untracked(), "draft-tag");
            // Opening a non-TagDraft context menu still closes tag editor cleanly.
            nb.open_context_menu(
                crate::notebook_state::NotebookContextTarget::Canvas { note_id },
                100.0,
                100.0,
                false,
            );
            assert!(nb.tag_editor_note_id.get_untracked().is_none());
            assert!(nb.tag_draft_input.get_untracked().is_empty());

            // 7. #068: format_readonly_code_fence expands fence past inner backticks and sanitizes lang.
            let fenced = crate::notebook_view::format_readonly_code_fence(
                "rust`\n# injected",
                "```rust\nfn main() {}\n```",
            );
            assert!(
                fenced.starts_with("````rust# injected\n") && fenced.ends_with("\n````"),
                "#068: readonly code fence must use >=4 backticks and strip backticks/newlines from lang, got: {fenced:?}"
            );

            nb.close_context_menu();

            // 8. #083: setup password mismatch live hint renders when pw != pw2 and !pw2.is_empty().
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Setup);
            nb.pw_input.set("StrongPassphrase!123".into());
            nb.pw_confirm_input.set("DifferentPass!456".into());

            view()
                .size_full()
                .child(crate::notebook_view::notebook_pane_view(store))
        }

        let cfg = EngineConfig::new(windowed_root::<Wave4aFixture>());
        let mut app = Headless::start(cfg).expect("start Wave4aFixture");
        app.wait_for("id:notebook-setup-pw-mismatch")
            .expect("#083: live password mismatch hint must render during vault setup");
    }

    #[test]
    fn wave4b_critical_md_sync_regen_confirm_mobile_tag_and_w4a_regressions() {
        use oarchat_core::{NoteBlock, NotePlaintextPayload};
        use std::sync::{Arc, Mutex, OnceLock};
        use std::time::Duration;
        use uuid::Uuid;

        // ---- Part 1: #001 (Critical MarkdownSource sync), #024 (Recovery Regen Confirm),
        // #075 (Hide biometric switch when unavailable), #078 (Share DM guard + preserve send_card),
        // W4a-F03 (RecoveryOptional guard), and #071/#081 (O(F+N) recursive folder counts). ----
        #[derive(Default)]
        struct DesktopCheck {
            regen_pending_before_confirm: Option<String>,
            share_sel_ch: Option<Uuid>,
            share_send_card: bool,
        }
        static DESKTOP_CHECK: OnceLock<Mutex<Option<Arc<Mutex<DesktopCheck>>>>> = OnceLock::new();
        let dcheck = Arc::new(Mutex::new(DesktopCheck::default()));
        *DESKTOP_CHECK
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(Arc::clone(&dcheck));

        #[component]
        fn Wave4bDesktopFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let nb = store.notebook;
            let ws_id = store.active_workspace_id.get_untracked();
            let uid = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            nb.seed_demo_vault_and_notes(ws_id, None, uid);

            // 1. #071/#081: Verify single-pass O(F+N) folder_recursive_counts_in matches per-folder count.
            let (all_f, all_n) = (nb.folders.get_untracked(), nb.notes.get_untracked());
            let fast_counts =
                crate::notebook_state::NotebookClientState::folder_recursive_counts_in(
                    &all_f, &all_n,
                );
            for f in &all_f {
                let slow = crate::notebook_state::NotebookClientState::folder_note_count_in(
                    &all_f, &all_n, f.id, true,
                );
                assert_eq!(
                    fast_counts.get(&f.id).copied().unwrap_or(0),
                    slow,
                    "O(F+N) folder_recursive_counts_in must match recursive count for folder {}",
                    f.id
                );
            }

            // 2. #001 (Critical): Starred filter + MarkdownSource edit on A -> unstar A ->
            // A's edit is flushed, active_note_id moves to B, md_source_draft syncs to B.
            let (note_a, note_b) = nb.notes.with_untracked(|all| (all[0].id, all[1].id));
            nb.notes.update(|all| {
                for n in all.iter_mut() {
                    n.is_starred = n.id == note_a || n.id == note_b;
                    if n.id == note_a {
                        n.is_locked = false;
                        n.unlocked_in_session = true;
                        n.payload = NotePlaintextPayload {
                            title: "Starred A".into(),
                            tags: Vec::new(),
                            blocks: vec![NoteBlock::Paragraph {
                                id: "pa".into(),
                                text: "Original A".into(),
                            }],
                        };
                    } else if n.id == note_b {
                        n.is_locked = false;
                        n.unlocked_in_session = true;
                        n.payload = NotePlaintextPayload {
                            title: "Starred B".into(),
                            tags: Vec::new(),
                            blocks: vec![NoteBlock::Paragraph {
                                id: "pb".into(),
                                text: "Distinct Body B".into(),
                            }],
                        };
                    }
                }
            });
            nb.bump_structure();
            nb.scope_filter
                .set(crate::notebook_state::NotebookScopeFilter::Starred);
            nb.active_note_id.set(Some(note_a));
            nb.editor_mode
                .set(crate::notebook_state::NotebookEditorMode::MarkdownSource);
            nb.sync_md_source_draft_for_active();
            nb.md_source_draft.set("Edited A In Source".to_string());
            nb.md_source_dirty_note.replace(Some(note_a));

            crate::notebook_api::toggle_note_star(store, note_a);

            let flushed_a = nb.find_any_note(note_a).expect("note A exists");
            assert!(
                flushed_a
                    .payload
                    .blocks
                    .iter()
                    .any(|b| matches!(b, NoteBlock::Paragraph { text, .. } if text.contains("Edited A In Source"))),
                "#001: unstarring active note in MarkdownSource must flush pending edits to note A"
            );
            assert_eq!(
                nb.active_note_id.get_untracked(),
                Some(note_b),
                "#001: unstarring note A under Starred filter must advance active_note_id to B"
            );
            let draft_now = nb.md_source_draft.get_untracked();
            assert!(
                draft_now.contains("Distinct Body B") && !draft_now.contains("Edited A In Source"),
                "#001: md_source_draft must sync to note B, got: {draft_now:?}"
            );

            // 3. W4a-F03: RecoveryOptional stage must NOT be overwritten by hydrate_notebook.
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::RecoveryOptional);
            nb.pending_recovery_code
                .set(Some("W4A-KEEP-REC-CODE".to_string()));
            crate::notebook_api::hydrate_notebook(store);
            assert_eq!(
                nb.vault_stage.get_untracked(),
                crate::notebook_state::NotebookVaultStage::RecoveryOptional,
                "W4a-F03: hydrate_notebook must not bypass RecoveryOptional stage"
            );
            assert_eq!(
                nb.pending_recovery_code.get_untracked().as_deref(),
                Some("W4A-KEEP-REC-CODE"),
                "W4a-F03: hydrate_notebook must not wipe pending_recovery_code"
            );

            // Reset to Unlocked with has_recovery_code = true & biometric_available = false
            // and open NotebookSecurity overlay to verify #024 + #075.
            nb.pending_recovery_code.set(None);
            nb.vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            nb.has_recovery_code.set(true);
            nb.biometric_available.set(false);
            store
                .overlay
                .set(Some(crate::state::ActiveOverlay::NotebookSecurity));

            // 4. #078: Keep ONLY a DM channel in store.channels so when NotebookShare opens,
            // it never falls back to DM or Uuid::nil() and preserves share_send_card = false.
            let dm_id = Uuid::new_v4();
            store.channels.update(|chs| {
                let mut ch = chs.remove(0);
                ch.id = dm_id;
                ch.name = "Alice DM".to_string();
                ch.kind = "dm".to_string();
                chs.clear();
                chs.push(ch);
            });
            store.active_channel_id.set(dm_id);
            nb.share_send_card.set(false);
            nb.share_selected_channel_id.set(Some(dm_id));

            effect(move || {
                let p = nb.pending_recovery_code.get();
                let sc = nb.share_selected_channel_id.get();
                let send = nb.share_send_card.get();
                if let Some(arc) = DESKTOP_CHECK.get().and_then(|m| m.lock().unwrap().clone()) {
                    let mut s = arc.lock().unwrap();
                    s.regen_pending_before_confirm = p;
                    s.share_sel_ch = sc;
                    s.share_send_card = send;
                }
            });

            view()
                .size_full()
                .relative()
                .child(
                    oarchat_ui::ui_pressable("w4b-open-share", move || {
                        store
                            .overlay
                            .set(Some(crate::state::ActiveOverlay::NotebookShare(note_b)));
                    })
                    .w(px(40.0))
                    .h(px(40.0)),
                )
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<Wave4bDesktopFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start Wave4bDesktopFixture");
        let gone = Duration::from_secs(3);

        app.wait_for("id:nb-security-dialog")
            .expect("security dialog mounted");
        // #075: biometric switch hidden when biometric_available == false.
        assert!(
            app.screen()
                .layout("id:nb-sec-bio-switch")
                .unwrap()
                .is_none(),
            "#075: biometric switch must not render when biometric_available is false"
        );
        // #024: clicking regen when has_recovery_code == true opens centered destructive confirm dialog.
        app.press("id:nb-sec-regen-rec")
            .expect("click regen recovery code");
        app.wait_for("id:nb-confirm-regen-recovery").expect(
            "#024: destructive confirmation dialog must appear before rotating recovery code",
        );
        assert!(
            dcheck
                .lock()
                .unwrap()
                .regen_pending_before_confirm
                .is_none(),
            "#024: recovery code must NOT rotate before user confirms"
        );
        // Dismiss confirm + security dialog, then open share dialog to verify #078.
        app.press("id:nb-confirm-regen-recovery-cancel")
            .expect("cancel regen confirm");
        app.wait_for_gone("id:nb-confirm-regen-recovery", gone)
            .expect("regen confirm dismissed");
        app.press("id:nb-sec-done").expect("close security dialog");
        app.wait_for_gone("id:nb-security-dialog", gone)
            .expect("security dialog closed");
        app.press("id:w4b-open-share").expect("open share dialog");
        app.wait_for("id:nb-share-dialog")
            .expect("share dialog mounted");
        {
            let snap = dcheck.lock().unwrap();
            assert_eq!(
                snap.share_sel_ch, None,
                "#078: share dialog must NOT fall back to DM channel or Uuid::nil()"
            );
            assert!(
                !snap.share_send_card,
                "#078: rendering share dialog must NOT silently reset share_send_card to true"
            );
        }

        // ---- Part 2: #025 (Mobile All chip clears tag_filter & renders clearable tag chip) ----
        type TagSnapSlot = OnceLock<Mutex<Option<Arc<Mutex<Option<String>>>>>>;
        static TAG_SNAP: TagSnapSlot = OnceLock::new();
        let tag_snap = Arc::new(Mutex::new(Some("#work".to_string())));
        *TAG_SNAP.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(Arc::clone(&tag_snap));

        #[component]
        fn Wave4bMobileTagFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 375.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let nb = store.notebook;
            let ws_id = store.active_workspace_id.get_untracked();
            let uid = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            nb.seed_demo_vault_and_notes(ws_id, None, uid);
            nb.scope_filter
                .set(crate::notebook_state::NotebookScopeFilter::All);
            nb.tag_filter.set(Some("#work".to_string()));
            effect(move || {
                let tf = nb.tag_filter.get();
                if let Some(arc) = TAG_SNAP.get().and_then(|m| m.lock().unwrap().clone()) {
                    *arc.lock().unwrap() = tf;
                }
            });
            view()
                .size_full()
                .child(crate::notebook_view::notebook_mobile_root_screen(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<Wave4bMobileTagFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(375.0), Points(760.0));
        let mut mapp = Headless::start(mcfg).expect("start Wave4bMobileTagFixture");
        mapp.wait_for("id:nb-m-active-tag-chip")
            .expect("#025: clearable active tag chip must render in mobile list");
        mapp.press("id:nb-ms-all")
            .expect("#025: tapping All chip clears active tag_filter");
        mapp.wait_for_gone("id:nb-m-active-tag-chip", gone)
            .expect("#025: active tag chip must disappear after tapping All");
        assert_eq!(
            *tag_snap.lock().unwrap(),
            None,
            "#025: tag_filter must be None after tapping All chip"
        );
    }

    #[test]
    fn wave5_polish_and_regression_closure() {
        use std::sync::{
            Arc, Mutex, OnceLock,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;
        use uuid::Uuid;

        let gone = Duration::from_secs(3);

        // ---- Part 1: W5-01 (Mobile Detail opens BOTH single-locked and trashed notes) ----
        let locked_note_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0005_0001);
        let trashed_note_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0005_0002);
        static M_DETAIL_OPEN: OnceLock<Mutex<Option<Arc<Mutex<bool>>>>> = OnceLock::new();
        let m_detail_open = Arc::new(Mutex::new(true));
        *M_DETAIL_OPEN
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(Arc::clone(&m_detail_open));

        #[component]
        fn Wave5MobileDetailFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 375.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let nb = store.notebook;
            let ws_id = store.active_workspace_id.get_untracked();
            let uid = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            nb.seed_demo_vault_and_notes(ws_id, None, uid);
            let now = chrono::Utc::now();
            let locked_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0005_0001);
            let trashed_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0005_0002);
            nb.notes.set(vec![
                crate::notebook_state::DecryptedNotebookNote {
                    id: locked_id,
                    workspace_id: ws_id,
                    owner_id: uid,
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: true,
                    unlocked_in_session: false,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: now,
                    updated_at: now,
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "Locked Secret".into(),
                        tags: vec![],
                        blocks: vec![],
                    },
                    dek: None,
                },
                crate::notebook_state::DecryptedNotebookNote {
                    id: trashed_id,
                    workspace_id: ws_id,
                    owner_id: uid,
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: Some(now),
                    created_at: now,
                    updated_at: now,
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "Trashed Note".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Paragraph {
                            id: "tp1".into(),
                            text: "Trash preview".into(),
                        }],
                    },
                    dek: None,
                },
            ]);
            nb.bump_structure();
            nb.active_note_id.set(Some(locked_id));
            nb.mobile_detail_open.set(true);
            effect(move || {
                let open = nb.mobile_detail_open.get();
                if let Some(arc) = M_DETAIL_OPEN.get().and_then(|m| m.lock().unwrap().clone()) {
                    *arc.lock().unwrap() = open;
                }
            });
            view()
                .size_full()
                .flex_col()
                .child(
                    oarchat_ui::ui_pressable("w5-switch-trashed", move || {
                        nb.active_note_id.set(Some(trashed_id));
                        nb.mobile_detail_open.set(true);
                    })
                    .w(px(44.0))
                    .h(px(44.0)),
                )
                .child(
                    view()
                        .flex_1()
                        .w_full()
                        .child(crate::notebook_view::notebook_mobile_detail_screen(store)),
                )
        }

        let mut mcfg = EngineConfig::new(windowed_root::<Wave5MobileDetailFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(375.0), Points(760.0));
        let mut mapp = Headless::start(mcfg).expect("start Wave5MobileDetailFixture");
        mapp.wait_for("id:nb-single-unlock-pw-btn")
            .expect("W5-01: mobile detail must mount single-note lock gate for locked notes");
        assert!(
            *m_detail_open.lock().unwrap(),
            "W5-01: opening a single-locked note must NOT reset mobile_detail_open to false"
        );
        mapp.press("id:w5-switch-trashed")
            .expect("switch to trashed note in mobile detail");
        mapp.wait_for("id:nb-m-trash-restore").expect(
            "W5-01: mobile detail must mount trash banner & restore button for trashed notes",
        );
        assert!(
            *m_detail_open.lock().unwrap(),
            "W5-01: opening a trashed note must NOT reset mobile_detail_open to false"
        );
        let _ = (locked_note_id, trashed_note_id);

        // ---- Part 2: W5-04/05/06/10 (Keystroke reactive isolation), W5-03 (Tablet folder sheet),
        // W5-07/08 (Uncopied recovery close confirm + Esc only closes inner confirm),
        // W5-09 (Share dialog auto-closes when target note is trashed remotely). ----
        #[derive(Default)]
        struct W5State {
            tablet_mobile_folder: Option<Uuid>,
            tablet_scope_folder: Option<Uuid>,
        }
        static W5_STATE: OnceLock<Mutex<Option<Arc<Mutex<W5State>>>>> = OnceLock::new();
        let w5_state = Arc::new(Mutex::new(W5State::default()));
        *W5_STATE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(Arc::clone(&w5_state));

        #[component]
        fn Wave5DesktopFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 900.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let nb = store.notebook;
            let ws_id = store.active_workspace_id.get_untracked();
            let uid = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            nb.seed_demo_vault_and_notes(ws_id, None, uid);
            let (note_a, note_b) = nb.notes.with_untracked(|all| (all[0].id, all[1].id));
            let first_folder_id = nb.folders.with_untracked(|fs| fs[0].id);

            // W5-04 / W5-05 / W5-10: verify keystrokes on note_a do NOT re-run
            // notes_len_memo, folder_counts_memo, or note_b's O(1) card gate.
            let len_runs = Arc::new(AtomicUsize::new(0));
            let fc_runs = Arc::new(AtomicUsize::new(0));
            let card_b_runs = Arc::new(AtomicUsize::new(0));
            let sync_runs = Arc::new(AtomicUsize::new(0));
            let len_memo = {
                let c = Arc::clone(&len_runs);
                computed(move || {
                    c.fetch_add(1, Ordering::SeqCst);
                    nb.notes_len_memo.get()
                })
            };
            let fc_memo = {
                let c = Arc::clone(&fc_runs);
                computed(move || {
                    c.fetch_add(1, Ordering::SeqCst);
                    nb.folder_counts_memo.get().len()
                })
            };
            let b_edit_seq = stored(0u64);
            let b_card_rev = computed(move || {
                let srev = nb.struct_rev.get();
                let nlen = nb.notes_len_memo.get();
                let flen = nb.folders.with(Vec::len);
                let (eid, eseq) = nb.last_edited_note.get();
                let mine = if eid == Some(note_b) {
                    b_edit_seq.replace(eseq);
                    eseq
                } else {
                    b_edit_seq.get()
                };
                (srev, nlen, flen, mine)
            });
            let b_snap = {
                let c = Arc::clone(&card_b_runs);
                computed(move || {
                    let _ = b_card_rev.get();
                    c.fetch_add(1, Ordering::SeqCst);
                    nb.notes.with_untracked(|all| all.len())
                })
            };
            // W5-06: verify sync_md_source_draft_for_active + flush_markdown_source_if_active
            // do NOT subscribe an enclosing memo to `nb.notes`.
            nb.active_note_id.set(Some(note_a));
            nb.editor_mode
                .set(crate::notebook_state::NotebookEditorMode::MarkdownSource);
            let sync_probe = {
                let c = Arc::clone(&sync_runs);
                computed(move || {
                    let _ = nb.struct_rev.get();
                    c.fetch_add(1, Ordering::SeqCst);
                    crate::notebook_api::flush_markdown_source_if_active(store, None);
                    nb.sync_md_source_draft_for_active();
                    1usize
                })
            };
            let _ = (
                len_memo.get(),
                fc_memo.get(),
                b_snap.get(),
                sync_probe.get(),
            );
            let (l0, f0, b0, s0) = (
                len_runs.load(Ordering::SeqCst),
                fc_runs.load(Ordering::SeqCst),
                card_b_runs.load(Ordering::SeqCst),
                sync_runs.load(Ordering::SeqCst),
            );
            for i in 0..5 {
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == note_a) {
                        n.payload.title = format!("Typed {i}");
                    }
                });
                nb.mark_note_content_edited(note_a);
                let _ = (
                    len_memo.get(),
                    fc_memo.get(),
                    b_snap.get(),
                    sync_probe.get(),
                );
            }
            assert_eq!(
                len_runs.load(Ordering::SeqCst),
                l0,
                "W5-04/10: notes_len_memo must NOT fire on plain-text keystrokes"
            );
            assert_eq!(
                fc_runs.load(Ordering::SeqCst),
                f0,
                "W5-10: folder_counts_memo must NOT fire on plain-text keystrokes"
            );
            assert_eq!(
                card_b_runs.load(Ordering::SeqCst),
                b0,
                "W5-05: editing note A must NOT re-snapshot sibling note B's card"
            );
            assert_eq!(
                sync_runs.load(Ordering::SeqCst),
                s0,
                "W5-06: sync_md_source_draft_for_active / flush_markdown_source_if_active must NOT subscribe to nb.notes"
            );

            // Prepare Security dialog with has_recovery_code = true for W5-07 & W5-08.
            nb.editor_mode
                .set(crate::notebook_state::NotebookEditorMode::RichBlocks);
            nb.has_recovery_code.set(true);
            nb.pending_recovery_code.set(None);
            store
                .overlay
                .set(Some(crate::state::ActiveOverlay::NotebookSecurity));

            effect(move || {
                let mf = nb.mobile_active_folder_id.get();
                let sf = match nb.scope_filter.get() {
                    crate::notebook_state::NotebookScopeFilter::Folder(fid) => Some(fid),
                    _ => None,
                };
                if let Some(arc) = W5_STATE.get().and_then(|m| m.lock().unwrap().clone()) {
                    let mut s = arc.lock().unwrap();
                    s.tablet_mobile_folder = mf;
                    s.tablet_scope_folder = sf;
                }
            });

            view()
                .size_full()
                .relative()
                .child(
                    oarchat_ui::ui_pressable("w5-open-share", move || {
                        store
                            .overlay
                            .set(Some(crate::state::ActiveOverlay::NotebookShare(note_a)));
                    })
                    .w(px(44.0))
                    .h(px(44.0)),
                )
                .child(
                    oarchat_ui::ui_pressable("w5-open-folder-sheet", move || {
                        store.overlay.set(Some(
                            crate::state::ActiveOverlay::NotebookFolderActionsSheet(
                                first_folder_id,
                            ),
                        ));
                    })
                    .w(px(44.0))
                    .h(px(44.0)),
                )
                .child(crate::panels::active_overlay_layer(store))
                .child(
                    oarchat_ui::ui_pressable("w5-trash-note-a", move || {
                        nb.notes.update(|all| {
                            if let Some(n) = all.iter_mut().find(|n| n.id == note_a) {
                                n.trashed_at = Some(chrono::Utc::now());
                            }
                        });
                        nb.bump_structure();
                    })
                    .absolute()
                    .top(px(0.0))
                    .right(px(0.0))
                    .w(px(24.0))
                    .h(px(24.0)),
                )
        }

        let mut dcfg = EngineConfig::new(windowed_root::<Wave5DesktopFixture>());
        dcfg.viewport = Size::new(Points(900.0), Points(760.0));
        let mut dapp = Headless::start(dcfg).expect("start Wave5DesktopFixture");

        // W5-08: Escape closes nested regen confirm dialog WITHOUT closing NotebookSecurity.
        dapp.wait_for("id:nb-security-dialog")
            .expect("security dialog mounted");
        dapp.press("id:nb-sec-regen-rec")
            .expect("open regen confirm");
        dapp.wait_for("id:nb-confirm-regen-recovery")
            .expect("regen confirm mounted");
        dapp.press_key("Escape")
            .expect("press Escape on regen confirm");
        dapp.wait_for_gone("id:nb-confirm-regen-recovery", gone)
            .expect("W5-08: Escape must dismiss regen confirm dialog");
        assert!(
            dapp.screen()
                .layout("id:nb-security-dialog")
                .unwrap()
                .is_some(),
            "W5-08: Escape on regen confirm must NOT close outer NotebookSecurity dialog"
        );

        // W5-07: Confirm regen -> uncopied recovery code blocks silent Done close & shows confirm.
        dapp.press("id:nb-sec-regen-rec")
            .expect("reopen regen confirm");
        dapp.wait_for("id:nb-confirm-regen-recovery")
            .expect("regen confirm mounted again");
        dapp.press("id:nb-confirm-regen-recovery-confirm")
            .expect("confirm recovery code regeneration");
        dapp.wait_for("id:nb-sec-recovery-card")
            .expect("new recovery code card displayed");
        dapp.press("id:nb-sec-done")
            .expect("click Done before copying recovery code");
        dapp.wait_for("id:nb-confirm-uncopied-recovery")
            .expect("W5-07: clicking Done with uncopied recovery code must open confirm dialog");
        // Pressing Escape dismisses ONLY the uncopied confirm dialog, keeping recovery code intact.
        dapp.press_key("Escape")
            .expect("press Escape on uncopied confirm");
        dapp.wait_for_gone("id:nb-confirm-uncopied-recovery", gone)
            .expect("W5-08: Escape dismisses uncopied confirm dialog");
        dapp.wait_for("id:nb-sec-recovery-card")
            .expect("W5-08: recovery code card must remain intact after Escape");
        // Copy recovery code -> Done now closes cleanly without confirmation!
        dapp.press("id:nb-sec-copy-rec")
            .expect("copy recovery code");
        dapp.press("id:nb-sec-done")
            .expect("click Done after copying recovery code");
        dapp.wait_for_gone("id:nb-security-dialog", gone)
            .expect("W5-07: Done must close security dialog after recovery code is copied");

        // W5-09: Share dialog auto-closes when target note is trashed remotely.
        dapp.press("id:w5-open-share").expect("open share dialog");
        dapp.wait_for("id:nb-share-dialog")
            .expect("share dialog mounted");
        dapp.press("id:w5-trash-note-a")
            .expect("simulate remote trash of target note");
        dapp.wait_for_gone("id:nb-share-dialog", gone)
            .expect("W5-09: share dialog must auto-close when target note is trashed");

        // W5-03: Tablet NotebookFolderActionsSheet -> nb-m-folder-new-note sets desktop
        // scope_filter = Folder(fid) and keeps mobile_active_folder_id == None.
        dapp.press("id:w5-open-folder-sheet")
            .expect("open folder actions sheet on tablet desktop shell");
        dapp.wait_for("id:nb-m-folder-new-note")
            .expect("folder new-note action mounted");
        dapp.press("id:nb-m-folder-new-note")
            .expect("create note in folder from tablet sheet");
        dapp.wait_for_gone("id:nb-m-folder-sheet", gone)
            .expect("folder actions sheet dismissed");
        {
            let snap = w5_state.lock().unwrap();
            assert_eq!(
                snap.tablet_mobile_folder, None,
                "W5-03: tablet folder sheet must NOT pollute mobile_active_folder_id"
            );
            assert!(
                snap.tablet_scope_folder.is_some(),
                "W5-03: tablet folder sheet must switch desktop scope_filter to target folder"
            );
        }
    }

    #[test]
    fn wave6_final_release_gate_regressions() {
        use std::time::Duration;
        use uuid::Uuid;

        let gone = Duration::from_secs(3);

        // ---- Part 1: W6-01/02 (Uncopied recovery code Escape guard + no panic on close after copy),
        // W6-03/04/07 (Unhydrated offline queue & WS guards), W6-05 (Single-note unlock keeps
        // shared unlock_gen intact), W6-09 (Online trash serializes behind pending debounce save),
        // W6-10 (reindex_all does not bump decrypt_gen), W6-14 (nb-m-blk-reorder host gating),
        // W6-16 (panel_editing reset across panel-closing paths). ----
        #[component]
        fn Wave6CoreAndSecurityFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let nb = store.notebook;
            let uid = Uuid::new_v4();
            let ws_unhydrated = Uuid::new_v4();
            let origin = "https://api.wave6.test";
            store.current_user_id.set(Some(uid));
            store.api_base_url.set(origin.to_string());

            // 1. W6-03 / W6-04 / W6-07: Unhydrated workspace offline queue & WS guards.
            let keep_note = Uuid::new_v4();
            let del_note = Uuid::new_v4();
            let mut q = crate::notebook_state::NotebookOfflineQueue::default();
            q.pending_note_creates.insert(keep_note);
            q.pending_note_creates.insert(del_note);
            crate::notebook_state::save_persisted_notebook_offline_queue(
                uid,
                origin,
                ws_unhydrated,
                &q,
            );
            store.live_mode.set(true);
            store.access_token.set(Some("w6-tok".to_string()));
            store.active_workspace_id.set(ws_unhydrated);
            nb.seed_demo_vault_and_notes(ws_unhydrated, None, uid);
            nb.hydrated_workspace.replace(None);
            nb.pending_offline_creates.with(|s| s.clear());
            // WS note deleted on active-but-unhydrated workspace prunes ONLY del_note.
            crate::notebook_api::handle_ws_note_deleted(store, ws_unhydrated, del_note);
            let after_del = crate::notebook_state::load_persisted_notebook_offline_queue(
                uid,
                origin,
                ws_unhydrated,
            );
            assert!(
                after_del.pending_note_creates.contains(&keep_note)
                    && !after_del.pending_note_creates.contains(&del_note),
                "W6-03: WS note_deleted on unhydrated workspace must remove ONLY deleted note"
            );
            // W6-04: WS upserted / folders_updated on unhydrated workspace must no-op.
            let seq_before = nb.last_sync_seq.get();
            crate::notebook_api::handle_ws_note_upserted(store, ws_unhydrated, keep_note, 5);
            crate::notebook_api::handle_ws_folders_updated(store, ws_unhydrated);
            assert_eq!(nb.last_sync_seq.get(), seq_before);
            // W6-07: offline write while unhydrated union-merges instead of wiping keep_note.
            store.access_token.set(None);
            let extra_fid = crate::notebook_api::create_encrypted_folder(
                store,
                "Offline W6".to_string(),
                None,
                oarchat_core::NotebookFolderColor::Tide,
                None,
            );
            let after_merge = crate::notebook_state::load_persisted_notebook_offline_queue(
                uid,
                origin,
                ws_unhydrated,
            );
            assert!(
                after_merge.pending_note_creates.contains(&keep_note)
                    && extra_fid
                        .is_some_and(|fid| after_merge.pending_folder_creates.contains(&fid)),
                "W6-07: persist_offline_queue while unhydrated must union-merge with unloaded disk queue"
            );
            nb.pending_folder_creates.with(|s| s.clear());
            nb.in_flight_folder_ops.with(|m| m.clear());
            nb.folders.set(Vec::new());
            nb.raw_encrypted_folders.replace(Vec::new());
            crate::notebook_state::clear_persisted_notebook_offline_queues_for_account(uid, origin);

            // Seed demo notes in an unlocked workspace for remaining checks.
            let active_ws = Uuid::new_v4();
            store.active_workspace_id.set(active_ws);
            nb.seed_demo_vault_and_notes(active_ws, None, uid);
            nb.hydrated_workspace.replace(Some(active_ws));
            let first_note = nb.notes.with_untracked(|all| all[0].id);

            // 2. W6-05: Single-note unlock bumps single_note_unlock_gen, NOT shared unlock_gen.
            store.live_mode.set(false);
            let ugen_before = nb.unlock_gen.get();
            let sugen_before = nb.single_note_unlock_gen.get();
            nb.single_lock_pw_input
                .set("OarChat-Quiet-Precision-2026".to_string());
            crate::notebook_api::verify_and_unlock_single_note(store, first_note);
            assert_eq!(
                nb.unlock_gen.get(),
                ugen_before,
                "W6-05: single-note unlock must NOT bump shared unlock_gen used by folder ops"
            );
            assert!(
                nb.single_note_unlock_gen.get() > sugen_before,
                "W6-05: single-note unlock must bump independent single_note_unlock_gen"
            );
            // Cancel the spawned KDF task cleanly via single_note_unlock_gen & reset busy.
            nb.single_note_unlock_gen.with(|g| *g = g.wrapping_add(1));
            nb.single_note_unlock_busy.replace(false);
            nb.busy.set(false);

            // 3. W6-09: Online move_note_to_trash with pending debounce edit queues serialized
            // PATCH -> /trash instead of firing direct POST /trash with stale ciphertext.
            store.live_mode.set(true);
            store.access_token.set(Some("w6-tok".to_string()));
            store.api_base_url.set("http://127.0.0.1:1".to_string());
            nb.save_debounce_gen.with(|m| {
                m.insert(first_note, 42);
            });
            crate::notebook_api::move_note_to_trash(store, first_note);
            assert_eq!(
                nb.pending_note_trash_ops
                    .with(|m| m.get(&first_note).copied()),
                Some(true),
                "W6-09: online trash with pending edit must register pending_note_trash_ops=true"
            );
            assert!(
                nb.pending_offline_saves.with(|s| s.contains(&first_note)),
                "W6-09: online trash with pending edit must preserve pending_offline_saves"
            );
            assert!(
                !nb.save_debounce_gen.with(|m| m.contains_key(&first_note)),
                "W6-09: online trash must cancel stale debounce timer"
            );
            // Bump session generation so the localhost:1 PATCH exits cleanly, then restore demo mode.
            store.session_generation.update(|g| *g = g.wrapping_add(1));
            store.live_mode.set(false);
            nb.pending_note_trash_ops.with(|m| m.clear());
            nb.pending_offline_saves.with(|s| s.clear());
            nb.in_flight_saves.with(|m| m.clear());

            // 4. W6-10: reindex_all() bumps search_index.epoch WITHOUT bumping nb.decrypt_gen.
            let dgen_before = nb.decrypt_gen.get();
            let ep_before = nb.search_index.with(|i| i.current_epoch());
            nb.reindex_all();
            assert_eq!(
                nb.decrypt_gen.get(),
                dgen_before,
                "W6-10: reindex_all() must NOT invalidate independent decrypt_gen"
            );
            assert!(
                nb.search_index.with(|i| i.current_epoch()) > ep_before,
                "W6-10: reindex_all() must still advance search_index.epoch"
            );

            // 5. W6-16: panel_editing resets across channel switch, sidebar drawer, and workspace files.
            nb.panel_editing.set(true);
            store.right_panel.set(RightPanel::ChannelNotebook);
            store.open_workspace_files(None);
            assert!(
                !nb.panel_editing.get_untracked(),
                "W6-16: open_workspace_files must reset notebook.panel_editing"
            );
            nb.panel_editing.set(true);
            store.right_panel.set(RightPanel::ChannelNotebook);
            let ch_id = store.channels.with_untracked(|chs| chs[0].id);
            store.select_channel(ch_id);
            assert!(
                !nb.panel_editing.get_untracked(),
                "W6-16: select_channel must reset notebook.panel_editing"
            );
            // Drawer branch of toggle_channel_sidebar (sidebar_as_drawer = true at 760px width).
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 760.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.pad_sidebar_drawer_open.set(false);
            nb.panel_editing.set(true);
            store.right_panel.set(RightPanel::ChannelNotebook);
            store.toggle_channel_sidebar();
            assert!(
                !nb.panel_editing.get_untracked(),
                "W6-16: toggle_channel_sidebar drawer branch must reset notebook.panel_editing"
            );

            // Reset viewport & open NotebookSecurity with uncopied recovery code for W6-01/02 UI test.
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1024.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            nb.has_recovery_code.set(true);
            nb.security_recovery_copied.set(false);
            nb.pending_recovery_code
                .set(Some("W601-W602-ABCD-EFGH".to_string()));
            store
                .overlay
                .set(Some(crate::state::ActiveOverlay::NotebookSecurity));

            view()
                .size_full()
                .relative()
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<Wave6CoreAndSecurityFixture>());
        cfg.viewport = Size::new(Points(1024.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start Wave6CoreAndSecurityFixture");

        app.wait_for("id:nb-security-dialog")
            .expect("security dialog mounted");
        app.wait_for("id:nb-sec-recovery-card")
            .expect("uncopied recovery card mounted");
        // W6-02: Pressing Escape directly while uncopied recovery code is shown MUST open
        // confirmation dialog instead of closing & discarding the code.
        app.press_key("Escape")
            .expect("press Escape with uncopied recovery code");
        app.wait_for("id:nb-confirm-uncopied-recovery")
            .expect("W6-02: Escape with uncopied recovery code must open confirm dialog");
        // Pressing Escape again dismisses ONLY the confirm dialog (zero re-open loop).
        app.press_key("Escape")
            .expect("press Escape to dismiss confirm dialog");
        app.wait_for_gone("id:nb-confirm-uncopied-recovery", gone)
            .expect("W6-02: second Escape must close only nested confirm dialog");
        app.wait_for("id:nb-sec-recovery-card")
            .expect("W6-02: security dialog & recovery card must stay intact");
        // W6-01 + W6-02: Copy recovery code then press Escape -> closes cleanly with zero panic.
        app.press("id:nb-sec-copy-rec").expect("copy recovery code");
        app.press_key("Escape")
            .expect("press Escape after copying recovery code");
        app.wait_for_gone("id:nb-security-dialog", gone)
            .expect("W6-02: Escape must close security dialog once recovery code is copied");

        // ---- Part 2: W6-14 (nb-m-blk-reorder hidden in ChannelNotebook panel, shown in mobile Detail) ----
        #[component]
        fn Wave6ReorderHostFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 375.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            let nb = store.notebook;
            let ws_id = store.active_workspace_id.get_untracked();
            let uid = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            nb.seed_demo_vault_and_notes(ws_id, None, uid);
            let (nid, bid) = nb.notes.with_untracked(|all| {
                let n = all.iter().find(|n| n.payload.blocks.len() >= 2).unwrap();
                (n.id, n.payload.blocks[0].id().to_string())
            });
            // Host 1: ChannelNotebook right panel on mobile -> MUST hide nb-m-blk-reorder.
            store.rail_view.set(RailView::Home);
            store.right_panel.set(RightPanel::ChannelNotebook);
            nb.mobile_detail_open.set(false);
            nb.open_context_menu(
                crate::notebook_state::NotebookContextTarget::Block {
                    note_id: nid,
                    block_id: bid.clone(),
                    selection_start: 0,
                    selection_end: 0,
                    selected_text: String::new(),
                },
                100.0,
                200.0,
                true,
            );
            let bid_detail = bid;
            view()
                .size_full()
                .relative()
                .child(crate::notebook_context_menu::render_notebook_context_menu_host(store))
                .child(
                    oarchat_ui::ui_pressable("w6-switch-mobile-detail", move || {
                        nb.close_context_menu();
                        store.rail_view.set(RailView::Notebook);
                        store.right_panel.set(RightPanel::None);
                        nb.mobile_detail_open.set(true);
                        nb.open_context_menu(
                            crate::notebook_state::NotebookContextTarget::Block {
                                note_id: nid,
                                block_id: bid_detail.clone(),
                                selection_start: 0,
                                selection_end: 0,
                                selected_text: String::new(),
                            },
                            100.0,
                            200.0,
                            true,
                        );
                    })
                    .absolute()
                    .top(px(0.0))
                    .right(px(0.0))
                    .w(px(32.0))
                    .h(px(32.0)),
                )
        }

        let mut rcfg = EngineConfig::new(windowed_root::<Wave6ReorderHostFixture>());
        rcfg.environment.os = nsh_core::platform::Os::Ios;
        rcfg.viewport = Size::new(Points(375.0), Points(760.0));
        let mut rapp = Headless::start(rcfg).expect("start Wave6ReorderHostFixture");
        rapp.wait_for("id:nb-m-blk-insert")
            .expect("mobile block sheet mounted in ChannelNotebook panel");
        assert!(
            rapp.screen()
                .layout("id:nb-m-blk-reorder")
                .unwrap()
                .is_none(),
            "W6-14: nb-m-blk-reorder must NOT render inside ChannelNotebook panel"
        );
        rapp.press("id:w6-switch-mobile-detail")
            .expect("open block sheet inside compact mobile Notebook Detail");
        rapp.wait_for("id:nb-m-blk-reorder")
            .expect("W6-14: nb-m-blk-reorder must render inside compact mobile Notebook Detail");
    }

    #[test]
    fn notebook_code_editor_backspace_selection_and_external_sync() {
        use crate::notebook_view::editor_position_to_utf16_offset;
        use nsh_base::EditorPosition;
        use oarchat_ui::ViewportProfile;

        // 1. UTF-16 offset conversion across ASCII, CRLF, and surrogate-pair emoji
        assert_eq!(
            editor_position_to_utf16_offset("abc\ndef", EditorPosition::new(0, 2)),
            2
        );
        assert_eq!(
            editor_position_to_utf16_offset("abc\ndef", EditorPosition::new(1, 3)),
            7
        );
        assert_eq!(
            editor_position_to_utf16_offset("😀a\nb", EditorPosition::new(0, 2)),
            2
        );
        assert_eq!(
            editor_position_to_utf16_offset("😀a\nb", EditorPosition::new(1, 1)),
            5
        );
        assert_eq!(
            editor_position_to_utf16_offset("ab\r\ncd", EditorPosition::new(1, 2)),
            6
        );

        // 2. Headless test: external `nb.notes` sync without `struct_rev` bump, selection
        //    recording, and empty code block Backspace converting back to Paragraph.
        let note_id = uuid::Uuid::from_u128(0xC0DE_0001);
        let code_bid = "blk-code-sync-1".to_string();
        let code_bid_c = code_bid.clone();

        #[component]
        fn CodeBlockRegressionFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                ..Default::default()
            });
            let nid = uuid::Uuid::from_u128(0xC0DE_0001);
            let bid = "blk-code-sync-1".to_string();
            let now = chrono::Utc::now();
            store
                .notebook
                .notes
                .set(vec![crate::notebook_state::DecryptedNotebookNote {
                    id: nid,
                    workspace_id: store.active_workspace_id.get_untracked(),
                    owner_id: store.current_user_id.get_untracked().unwrap_or_default(),
                    scope: "private".into(),
                    channel_id: None,
                    archived_channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    unlocked_in_session: true,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: now,
                    updated_at: now,
                    member_count: 1,
                    payload: oarchat_core::NotePlaintextPayload {
                        title: "Code Regression".into(),
                        tags: vec![],
                        blocks: vec![oarchat_core::NoteBlock::Code {
                            id: bid.clone(),
                            lang: "rust".into(),
                            code: "let x = 1;".into(),
                        }],
                    },
                    dek: None,
                }]);
            store.notebook.active_note_id.set(Some(nid));
            store
                .notebook
                .vault_stage
                .set(crate::notebook_state::NotebookVaultStage::Unlocked);
            store.rail_view.set(crate::state::RailView::Notebook);

            let bid_ext = bid.clone();
            let bid_clr = bid.clone();
            let bid_foc = bid.clone();
            let bid_probe = bid.clone();
            let probe = dynamic(move || {
                let srev = store.notebook.struct_rev.get();
                let kind = store.notebook.notes.with(|ns| {
                    ns.iter()
                        .find(|n| n.id == nid)
                        .and_then(|n| n.payload.blocks.first())
                        .map(|b| match b {
                            oarchat_core::NoteBlock::Code { .. } => "code",
                            oarchat_core::NoteBlock::Paragraph { .. } => "para",
                            _ => "other",
                        })
                        .unwrap_or("missing")
                });
                let sel = store.notebook.selection_for(&bid_probe);
                text(format!(
                    "cb:kind={kind}:srev={srev}:sel={},{}",
                    sel.0, sel.1
                ))
            });

            view()
                .size_full()
                .flex_col()
                .child(
                    oarchat_ui::ui_row(6.0)
                        .child(
                            oarchat_ui::ui_pressable("cb-ext-sync", move || {
                                store.notebook.notes.update(|ns| {
                                    if let Some(n) = ns.iter_mut().find(|n| n.id == nid)
                                        && let Some(oarchat_core::NoteBlock::Code { code, .. }) =
                                            n.payload.blocks.iter_mut().find(|b| b.id() == bid_ext)
                                    {
                                        *code = "fn synced_externally() {}".into();
                                    }
                                });
                            })
                            .child(text("ext-sync")),
                        )
                        .child(
                            oarchat_ui::ui_pressable("cb-clear-code", move || {
                                store.notebook.notes.update(|ns| {
                                    if let Some(n) = ns.iter_mut().find(|n| n.id == nid)
                                        && let Some(oarchat_core::NoteBlock::Code { code, .. }) =
                                            n.payload.blocks.iter_mut().find(|b| b.id() == bid_clr)
                                    {
                                        code.clear();
                                    }
                                });
                            })
                            .child(text("clear-code")),
                        )
                        .child(
                            oarchat_ui::ui_pressable("cb-focus-code", move || {
                                store.notebook.request_focus_block(bid_foc.clone());
                            })
                            .child(text("focus-code")),
                        ),
                )
                .child(probe)
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::notebook_view::notebook_pane_view(store)),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<CodeBlockRegressionFixture>());
        cfg.environment.os = nsh_core::platform::Os::Linux;
        cfg.viewport = Size::new(Points(1280.0), Points(860.0));
        let mut app = Headless::start(cfg).expect("start CodeBlockRegressionFixture");
        let _ = note_id;

        app.wait_for(&format!("id:nb-code-txt-{code_bid_c}"))
            .expect("code editor mounted");
        app.wait_for("text:cb:kind=code:srev=0:sel=0,0")
            .expect("initial code block state");

        // External update without bumping struct_rev must sync into Editor
        app.press("id:cb-ext-sync")
            .expect("trigger external code sync");
        app.wait_for("text:fn synced_externally() {}").expect(
            "controlled Editor must display external note update without struct_rev remount",
        );
        app.wait_for("text:cb:kind=code:srev=0:sel=0,0")
            .expect("external code sync must keep srev=0");

        // Clear code, focus the Editor, and press Backspace -> converts empty Code block to Paragraph
        app.press("id:cb-clear-code")
            .expect("clear code block externally");
        app.press("id:cb-focus-code")
            .expect("focus empty code editor via focus_block_req");
        app.press_key("Backspace")
            .expect("press Backspace in empty focused code editor");
        app.wait_for("text:cb:kind=para:srev=1:sel=0,0")
            .expect("Backspace in empty Code block must convert in-place to Paragraph");
    }

    #[test]
    fn notebook_redesign_desktop_topbar_alignment_mode_dropdown_and_mobile_liquid_glass_dock() {
        use crate::notebook_state::DecryptedNotebookNote;
        use oarchat_core::{NoteBlock, NotePlaintextPayload};
        use oarchat_ui::ViewportProfile;
        use uuid::Uuid;

        // 1. Desktop (1280x840): Breadcrumb vertical alignment, Scope-before-Folder,
        // compact Mode dropdown, unlocked padlock hidden, E2EE pill in document meta strip.
        #[component]
        fn DesktopRedesignFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let ch_id = store
                .channels
                .with_untracked(|cs| cs.first().map(|c| c.id).unwrap_or_else(Uuid::new_v4));
            let owner_id = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            let nid = Uuid::from_u128(0x9901_0001);
            let now = chrono::Utc::now();
            let note = DecryptedNotebookNote {
                id: nid,
                workspace_id: store.active_workspace_id.get_untracked(),
                owner_id,
                scope: "channel".into(),
                channel_id: Some(ch_id),
                archived_channel_id: None,
                folder_id: None,
                is_pinned: false,
                is_starred: false,
                is_locked: false,
                unlocked_in_session: true,
                key_epoch: 1,
                version: 1,
                trashed_at: None,
                created_at: now,
                updated_at: now,
                member_count: 5,
                payload: NotePlaintextPayload {
                    title: "Q1 Roadmap".into(),
                    tags: vec![],
                    blocks: vec![
                        NoteBlock::Heading {
                            id: "h1".into(),
                            level: 2,
                            text: "Topbar Goals".into(),
                        },
                        NoteBlock::Paragraph {
                            id: "p1".into(),
                            text: "Quiet Precision v5.0".into(),
                        },
                    ],
                },
                dek: None,
            };
            store.notebook.vault_stage.set(NotebookVaultStage::Unlocked);
            store.notebook.notes.set(vec![note]);
            store.notebook.active_note_id.set(Some(nid));
            store
                .notebook
                .editor_mode
                .set(NotebookEditorMode::RichBlocks);

            let lock_probe_btn = oarchat_ui::ui_pressable("test-toggle-note-locked", move || {
                store.notebook.notes.update(|ns| {
                    if let Some(n) = ns.iter_mut().find(|n| n.id == nid) {
                        n.is_locked = !n.is_locked;
                        n.unlocked_in_session = true;
                    }
                });
                store.notebook.bump_structure();
            })
            .w(px(14.0))
            .h(px(14.0));

            view()
                .relative()
                .size_full()
                .child(crate::notebook_view::notebook_pane_view(store))
                .child(
                    view()
                        .absolute()
                        .top(px(2.0))
                        .left(px(2.0))
                        .child(lock_probe_btn),
                )
        }

        let mut dcfg = EngineConfig::new(windowed_root::<DesktopRedesignFixture>());
        dcfg.environment.os = nsh_core::platform::Os::MacOs;
        dcfg.viewport = Size::new(Points(1280.0), Points(840.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopRedesignFixture");

        dapp.wait_for("id:nb-ed-scope-crumb")
            .expect("desktop scope crumb mounted");
        dapp.wait_for("id:nb-ed-folder-crumb")
            .expect("desktop folder crumb mounted");
        dapp.wait_for("id:nb-editor-mode-switcher")
            .expect("desktop compact mode dropdown mounted");
        dapp.wait_for("id:nb-ed-e2ee-pill")
            .expect("E2EE inline badge mounted in metadata strip");

        let scope_b = dapp
            .screen()
            .layout("id:nb-ed-scope-crumb")
            .unwrap()
            .unwrap()
            .bounds;
        let folder_b = dapp
            .screen()
            .layout("id:nb-ed-folder-crumb")
            .unwrap()
            .unwrap()
            .bounds;
        let mode_b = dapp
            .screen()
            .layout("id:nb-editor-mode-switcher")
            .unwrap()
            .unwrap()
            .bounds;
        let meta_b = dapp
            .screen()
            .layout("id:nb-meta-tags-row")
            .unwrap()
            .unwrap()
            .bounds;
        let e2ee_b = dapp
            .screen()
            .layout("id:nb-ed-e2ee-pill")
            .unwrap()
            .unwrap()
            .bounds;
        let topbar_b = dapp
            .screen()
            .layout("id:nb-editor-topbar")
            .unwrap()
            .unwrap()
            .bounds;

        // Scope precedes folder AND centers on exact same vertical baseline (fixes floating bug!)
        let scope_cy = scope_b.origin.y.0 + scope_b.size.height.0 * 0.5;
        let folder_cy = folder_b.origin.y.0 + folder_b.size.height.0 * 0.5;
        assert!(
            scope_b.origin.x.0 < folder_b.origin.x.0,
            "channel scope crumb must appear before folder crumb (scope_x={}, folder_x={})",
            scope_b.origin.x.0,
            folder_b.origin.x.0
        );
        assert!(
            (scope_cy - folder_cy).abs() <= 1.0,
            "scope and folder crumbs must align vertically (scope_cy={scope_cy}, folder_cy={folder_cy})"
        );

        // Compact mode dropdown saves >100pt over bulky 230pt 3-segment switcher
        assert!(
            mode_b.size.width.0 <= 130.0 && (mode_b.size.height.0 - 30.0).abs() <= 0.5,
            "compact mode dropdown must be <= 130pt wide and 30pt tall, got {}x{}",
            mode_b.size.width.0,
            mode_b.size.height.0
        );

        // Editorial canvas width & optical H1-vs-Paragraph left/right symmetry:
        // H1 title and body paragraph must share the exact same left & right text edges
        // (zero 28pt drag-handle indentation skew, zero 54pt invisible hover-ctrl squeeze)
        // and exceed the old cramped 680pt cap.
        let canvas_b = dapp
            .screen()
            .layout("id:nb-doc-canvas")
            .unwrap()
            .unwrap()
            .bounds;
        let title_b = dapp
            .screen()
            .layout("id:nb-doc-title-input")
            .unwrap()
            .unwrap()
            .bounds;
        let para_b = dapp.screen().layout("id:nb-p-p1").unwrap().unwrap().bounds;
        assert!(
            canvas_b.size.width.0 > 700.0,
            "desktop notebook canvas must fill pane beyond old cramped 680pt cap, got {}",
            canvas_b.size.width.0
        );
        assert!(
            (title_b.origin.x.0 - para_b.origin.x.0).abs() <= 1.5,
            "H1 title and paragraph text must align flush on left edge (title_x={}, para_x={})",
            title_b.origin.x.0,
            para_b.origin.x.0
        );
        let title_r = title_b.origin.x.0 + title_b.size.width.0;
        let para_r = para_b.origin.x.0 + para_b.size.width.0;
        assert!(
            (title_r - para_r).abs() <= 1.5,
            "H1 title and paragraph text must align flush on right edge without hover-control squeeze (title_r={title_r}, para_r={para_r})"
        );

        // E2EE pill moved out of topbar into document metadata strip
        assert!(
            e2ee_b.origin.y.0 >= topbar_b.origin.y.0 + topbar_b.size.height.0 - 0.5
                && e2ee_b.origin.y.0 >= meta_b.origin.y.0 - 0.5
                && e2ee_b.origin.y.0 + e2ee_b.size.height.0
                    <= meta_b.origin.y.0 + meta_b.size.height.0 + 1.0,
            "E2EE pill must render inside document metadata strip below topbar (e2ee={e2ee_b:?}, meta={meta_b:?})"
        );

        // Unlocked note must NOT display confusing open-padlock icon in topbar
        assert!(
            dapp.screen().layout("id:nb-ed-lock-btn").unwrap().is_none(),
            "unlocked note must hide topbar lock button"
        );
        dapp.press("id:test-toggle-note-locked")
            .expect("lock note via state");
        dapp.wait_for("id:nb-ed-lock-btn")
            .expect("locked note must surface amber locked pill in topbar");

        // Compact mode dropdown opens popover and switches modes cleanly
        dapp.press("id:nb-editor-mode-switcher")
            .expect("open mode dropdown");
        dapp.wait_for("id:nb-editor-mode-popover")
            .expect("mode dropdown popover shown");
        dapp.wait_for("id:nb-mode-rich").expect("rich option shown");
        dapp.wait_for("id:nb-mode-source")
            .expect("markdown option shown");
        dapp.wait_for("id:nb-mode-preview")
            .expect("preview option shown");
        dapp.press("id:nb-mode-preview")
            .expect("switch to preview via dropdown");
        dapp.wait_for("id:nb-preview-back-edit")
            .expect("preview mode active");

        // 2. Mobile (320x640 narrow touch): Liquid Glass Read Dock + TOC Sheet + Frameless Edit Bar
        #[component]
        fn MobileRedesignFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let ch_id = store
                .channels
                .with_untracked(|cs| cs.first().map(|c| c.id).unwrap_or_else(Uuid::new_v4));
            let owner_id = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            let nid = Uuid::from_u128(0x9901_0002);
            let now = chrono::Utc::now();
            let note = DecryptedNotebookNote {
                id: nid,
                workspace_id: store.active_workspace_id.get_untracked(),
                owner_id,
                scope: "channel".into(),
                channel_id: Some(ch_id),
                archived_channel_id: None,
                folder_id: None,
                is_pinned: false,
                is_starred: false,
                is_locked: false,
                unlocked_in_session: true,
                key_epoch: 1,
                version: 1,
                trashed_at: None,
                created_at: now,
                updated_at: now,
                member_count: 5,
                payload: NotePlaintextPayload {
                    title: "Mobile Plan".into(),
                    tags: vec![],
                    blocks: vec![
                        NoteBlock::Heading {
                            id: "mh1".into(),
                            level: 2,
                            text: "Section One".into(),
                        },
                        NoteBlock::Paragraph {
                            id: "mp1".into(),
                            text: "Liquid glass capsule body".into(),
                        },
                    ],
                },
                dek: None,
            };
            store.notebook.vault_stage.set(NotebookVaultStage::Unlocked);
            store.notebook.notes.set(vec![note]);
            store.notebook.active_note_id.set(Some(nid));
            store.notebook.mobile_detail_open.set(true);
            store.notebook.mobile_editing.set(false);
            store
                .notebook
                .editor_mode
                .set(NotebookEditorMode::RichBlocks);

            view()
                .relative()
                .size_full()
                .child(crate::notebook_view::notebook_mobile_detail_screen(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileRedesignFixture>());
        mcfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileRedesignFixture");

        mapp.wait_for("id:nb-m-read-glass-dock")
            .expect("mobile Liquid Glass read dock mounted");
        let dock_b = mapp
            .screen()
            .layout("id:nb-m-read-glass-dock")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            dock_b.origin.x.0 >= -0.5 && dock_b.origin.x.0 + dock_b.size.width.0 <= 320.5,
            "Liquid Glass read dock must stay inside 320pt narrow viewport (got {dock_b:?})"
        );
        for tid in [
            "nb-m-dock-toc",
            "nb-m-dock-star",
            "nb-m-dock-share",
            "nb-m-edit-toggle",
        ] {
            let b = mapp
                .screen()
                .layout(&format!("id:{tid}"))
                .unwrap()
                .unwrap_or_else(|| panic!("expected {tid} inside Liquid Glass dock"))
                .bounds;
            assert!(
                b.size.height.0 >= 44.0 - 0.5 && b.size.width.0 >= 44.0 - 0.5,
                "mobile dock target {tid} must be >= 44x44pt, got {}x{}",
                b.size.width.0,
                b.size.height.0
            );
        }

        // Open Mobile TOC bottom sheet from Liquid Glass dock
        mapp.press("id:nb-m-dock-toc").expect("tap dock TOC");
        mapp.wait_for("id:nb-m-toc-sheet")
            .expect("mobile TOC bottom sheet opened");
        mapp.wait_for("id:nb-m-toc-item-0")
            .expect("heading item rendered in mobile TOC sheet");
        mapp.press("id:nb-m-toc-item-0")
            .expect("select heading in mobile TOC");
        mapp.wait_for_gone("id:nb-m-toc-sheet", std::time::Duration::from_millis(600))
            .expect("mobile TOC sheet closed after selection");

        // Tap Edit CTA in Liquid Glass dock -> switches to frameless keyboard bar & Done button
        mapp.press("id:nb-m-edit-toggle")
            .expect("enter edit mode from Liquid Glass dock");
        mapp.wait_for("id:nb-m-kbd-bar")
            .expect("frameless mobile keyboard accessory bar mounted");
        assert!(
            mapp.screen()
                .layout("id:nb-m-read-glass-dock")
                .unwrap()
                .is_none(),
            "Liquid Glass read dock must unmount in Edit Mode"
        );
        let kbd_b = mapp
            .screen()
            .layout("id:nb-m-kbd-bar")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            kbd_b.origin.x.0 >= -0.5 && kbd_b.origin.x.0 + kbd_b.size.width.0 <= 320.5,
            "frameless keyboard bar must fit inside 320pt narrow viewport (got {kbd_b:?})"
        );
        // Edit mode uses leading-aligned title column between back button and Done pill
        let title_col_b = mapp
            .screen()
            .layout("id:nb-m-header-title-col")
            .unwrap()
            .expect("mobile edit title column mounted")
            .bounds;
        let back_b = mapp
            .screen()
            .layout("id:rail-mobile-back")
            .unwrap()
            .expect("mobile back button bounds")
            .bounds;
        let done_b = mapp
            .screen()
            .layout("id:nb-m-edit-toggle")
            .unwrap()
            .expect("mobile Done pill bounds")
            .bounds;
        assert!(
            title_col_b.origin.x.0 >= back_b.origin.x.0 + back_b.size.width.0 - 0.5
                && title_col_b.origin.x.0 + title_col_b.size.width.0 <= done_b.origin.x.0 + 0.5,
            "mobile edit header title column must sit cleanly between back and Done buttons (title={title_col_b:?}, back={back_b:?}, done={done_b:?})"
        );
        mapp.press("id:nb-m-edit-toggle")
            .expect("exit edit mode via Done pill");
        mapp.wait_for("id:nb-m-read-glass-dock")
            .expect("Liquid Glass read dock restored after Done");

        // 3. Mobile unlocked locked-note shows 44x44pt quick re-lock button in header
        #[component]
        fn MobileRelockHeaderFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(ViewportProfile {
                width: 375.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let nid = Uuid::from_u128(0x7709_0011);
            let owner_id = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            let now = chrono::Utc::now();
            store.notebook.vault_stage.set(NotebookVaultStage::Unlocked);
            store.notebook.notes.set(vec![DecryptedNotebookNote {
                id: nid,
                workspace_id: store.active_workspace_id.get_untracked(),
                owner_id,
                scope: "private".into(),
                channel_id: None,
                archived_channel_id: None,
                folder_id: None,
                is_pinned: false,
                is_starred: false,
                is_locked: true,
                unlocked_in_session: true,
                key_epoch: 1,
                version: 1,
                trashed_at: None,
                created_at: now,
                updated_at: now,
                member_count: 1,
                payload: NotePlaintextPayload {
                    title: "Secret Design Doc".into(),
                    tags: vec![],
                    blocks: vec![NoteBlock::Paragraph {
                        id: "sp1".into(),
                        text: "Encrypted body".into(),
                    }],
                },
                dek: None,
            }]);
            store.notebook.active_note_id.set(Some(nid));
            store.notebook.mobile_detail_open.set(true);
            view()
                .relative()
                .size_full()
                .child(crate::notebook_view::notebook_mobile_detail_screen(store))
        }

        let mut rcfg = EngineConfig::new(windowed_root::<MobileRelockHeaderFixture>());
        rcfg.viewport = Size::new(Points(375.0), Points(812.0));
        let mut rapp = Headless::start(rcfg).expect("start MobileRelockHeaderFixture");
        rapp.wait_for("id:nb-m-relock-btn")
            .expect("mobile quick re-lock button must render for unlocked single-locked note");
        let relock_b = rapp
            .screen()
            .layout("id:nb-m-relock-btn")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            relock_b.size.width.0 >= 44.0 - 0.5 && relock_b.size.height.0 >= 44.0 - 0.5,
            "mobile re-lock button must meet >= 44x44pt touch target, got {}x{}",
            relock_b.size.width.0,
            relock_b.size.height.0
        );
    }

    #[test]
    fn notebook_card_long_title_truncates_without_overlapping_timestamp_desktop_and_mobile() {
        use crate::notebook_state::DecryptedNotebookNote;
        use oarchat_core::{NoteBlock, NotePlaintextPayload};
        use oarchat_ui::ViewportProfile;
        use uuid::Uuid;

        let nid = Uuid::from_u128(0x9902_0001);

        // 1. Desktop (1280x800): verify card title never overlaps timestamp or overflows card border.
        #[component]
        fn DesktopLongTitleCardFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let nid = Uuid::from_u128(0x9902_0001);
            let ch_id = store
                .channels
                .with_untracked(|cs| cs.first().map(|c| c.id).unwrap_or_else(Uuid::new_v4));
            let owner_id = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            let now = chrono::Utc::now();
            store.notebook.vault_stage.set(NotebookVaultStage::Unlocked);
            store.notebook.notes.set(vec![DecryptedNotebookNote {
                id: nid,
                workspace_id: store.active_workspace_id.get_untracked(),
                owner_id,
                scope: "channel".into(),
                channel_id: Some(ch_id),
                archived_channel_id: None,
                folder_id: None,
                is_pinned: false,
                is_starred: true,
                is_locked: false,
                unlocked_in_session: true,
                key_epoch: 1,
                version: 1,
                trashed_at: None,
                created_at: now,
                updated_at: now,
                member_count: 3,
                payload: NotePlaintextPayload {
                    title: "LongNotebookTitleWithoutSpacesABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789OverflowCheck".into(),
                    tags: vec![],
                    blocks: vec![NoteBlock::Paragraph {
                        id: "p1".into(),
                        text: "Preview snippet line that should also truncate cleanly within the card".into(),
                    }],
                },
                dek: None,
            }]);
            store.notebook.active_note_id.set(Some(nid));
            view()
                .relative()
                .size_full()
                .child(crate::notebook_view::notebook_pane_view(store))
        }

        let mut dcfg = EngineConfig::new(windowed_root::<DesktopLongTitleCardFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopLongTitleCardFixture");
        let card_sel = format!("id:nb-card-{nid}");
        let title_sel = format!("id:nb-card-title-{nid}");
        let time_sel = format!("id:nb-card-time-{nid}");
        dapp.wait_for(&title_sel)
            .expect("desktop card title mounted");
        let card_b = dapp.screen().layout(&card_sel).unwrap().unwrap().bounds;
        let title_b = dapp.screen().layout(&title_sel).unwrap().unwrap().bounds;
        let time_b = dapp.screen().layout(&time_sel).unwrap().unwrap().bounds;
        let card_right = card_b.origin.x.0 + card_b.size.width.0;
        let title_right = title_b.origin.x.0 + title_b.size.width.0;
        let time_right = time_b.origin.x.0 + time_b.size.width.0;
        assert!(
            title_b.size.width.0 > 40.0 && time_b.size.width.0 > 20.0,
            "desktop title/time must remain visible (title={title_b:?}, time={time_b:?})"
        );
        assert!(
            title_right <= time_b.origin.x.0 - 4.0,
            "desktop card title must truncate before timestamp without overlap (title_right={title_right}, time_left={})",
            time_b.origin.x.0
        );
        assert!(
            title_right <= card_right && time_right <= card_right,
            "desktop card title and time must stay within card right edge ({card_right}, title_right={title_right}, time_right={time_right})"
        );

        // 2. Narrow Mobile (320x640, 130% text scale): verify card title never overlaps timestamp or overflows.
        #[component]
        fn MobileLongTitleCardFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.3,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let nid = Uuid::from_u128(0x9902_0001);
            let ch_id = store
                .channels
                .with_untracked(|cs| cs.first().map(|c| c.id).unwrap_or_else(Uuid::new_v4));
            let owner_id = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            let now = chrono::Utc::now();
            store.notebook.vault_stage.set(NotebookVaultStage::Unlocked);
            store.notebook.notes.set(vec![DecryptedNotebookNote {
                id: nid,
                workspace_id: store.active_workspace_id.get_untracked(),
                owner_id,
                scope: "channel".into(),
                channel_id: Some(ch_id),
                archived_channel_id: None,
                folder_id: None,
                is_pinned: false,
                is_starred: true,
                is_locked: false,
                unlocked_in_session: true,
                key_epoch: 1,
                version: 1,
                trashed_at: None,
                created_at: now,
                updated_at: now,
                member_count: 3,
                payload: NotePlaintextPayload {
                    title: "LongNotebookTitleWithoutSpacesABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789OverflowCheck".into(),
                    tags: vec![],
                    blocks: vec![NoteBlock::Paragraph {
                        id: "p1".into(),
                        text: "Preview snippet line that should also truncate cleanly within the card".into(),
                    }],
                },
                dek: None,
            }]);
            store.notebook.mobile_detail_open.set(false);
            view()
                .relative()
                .size_full()
                .child(crate::notebook_view::notebook_pane_view(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileLongTitleCardFixture>());
        mcfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileLongTitleCardFixture");
        mapp.wait_for(&title_sel)
            .expect("mobile card title mounted");
        let m_card_b = mapp.screen().layout(&card_sel).unwrap().unwrap().bounds;
        let m_title_b = mapp.screen().layout(&title_sel).unwrap().unwrap().bounds;
        let m_time_b = mapp.screen().layout(&time_sel).unwrap().unwrap().bounds;
        let m_card_right = m_card_b.origin.x.0 + m_card_b.size.width.0;
        let m_title_right = m_title_b.origin.x.0 + m_title_b.size.width.0;
        let m_time_right = m_time_b.origin.x.0 + m_time_b.size.width.0;
        assert!(
            m_title_b.size.width.0 > 40.0 && m_time_b.size.width.0 > 20.0,
            "mobile title/time must remain visible (title={m_title_b:?}, time={m_time_b:?})"
        );
        assert!(
            m_title_right <= m_time_b.origin.x.0 - 4.0,
            "mobile card title must truncate before timestamp without overlap (title_right={m_title_right}, time_left={})",
            m_time_b.origin.x.0
        );
        assert!(
            m_title_right <= m_card_right && m_time_right <= m_card_right && m_card_right <= 320.5,
            "mobile card title and time must stay within card right edge and 320pt viewport (card_right={m_card_right}, title_right={m_title_right}, time_right={m_time_right})"
        );
    }

    #[test]
    fn notebook_folder_module_polish_desktop_popover_and_mobile_chip_and_see_all() {
        use crate::notebook_state::{DecryptedNotebookFolder, DecryptedNotebookNote};
        use oarchat_core::{
            FolderPlaintextPayload, NoteBlock, NotePlaintextPayload, NotebookFolderColor,
        };
        use oarchat_ui::ViewportProfile;
        use uuid::Uuid;

        let f_child = Uuid::from_u128(0x9903_0002);

        // 1. Mobile (320x640): compact <= 28pt visible folder pill inside >= 44pt touch hit-box,
        // staying strictly inside 320pt width even for deeply nested long folder path.
        #[component]
        fn MobileFolderChipFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let f_root = Uuid::from_u128(0x9903_0001);
            let f_child = Uuid::from_u128(0x9903_0002);
            let ws_id = store.active_workspace_id.get_untracked();
            let owner_id = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            let now = chrono::Utc::now();
            let mk_f = |id: Uuid,
                        parent: Option<Uuid>,
                        name: &str,
                        color: NotebookFolderColor,
                        order: i32| DecryptedNotebookFolder {
                id,
                workspace_id: ws_id,
                owner_id,
                parent_folder_id: parent,
                sort_order: order,
                version: 1,
                created_at: now,
                updated_at: now,
                payload: FolderPlaintextPayload {
                    name: name.into(),
                    color,
                },
            };
            let nid = Uuid::from_u128(0x9903_0100);
            store.notebook.folders.set(vec![
                mk_f(f_root, None, "ProductSpecs", NotebookFolderColor::Tide, 0),
                mk_f(
                    f_child,
                    Some(f_root),
                    "VeryLongNestedChildFolderNameABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
                    NotebookFolderColor::Emerald,
                    0,
                ),
                mk_f(
                    Uuid::from_u128(0x9903_0003),
                    None,
                    "Meetings",
                    NotebookFolderColor::Amber,
                    1,
                ),
                mk_f(
                    Uuid::from_u128(0x9903_0004),
                    None,
                    "Design",
                    NotebookFolderColor::Violet,
                    2,
                ),
                mk_f(
                    Uuid::from_u128(0x9903_0005),
                    None,
                    "Archive",
                    NotebookFolderColor::Terracotta,
                    3,
                ),
            ]);
            store.notebook.notes.set(vec![DecryptedNotebookNote {
                id: nid,
                workspace_id: ws_id,
                owner_id,
                scope: "private".into(),
                channel_id: None,
                archived_channel_id: None,
                folder_id: Some(f_child),
                is_pinned: false,
                is_starred: false,
                is_locked: false,
                unlocked_in_session: true,
                key_epoch: 1,
                version: 1,
                trashed_at: None,
                created_at: now,
                updated_at: now,
                member_count: 1,
                payload: NotePlaintextPayload {
                    title: "Folder Polish Note".into(),
                    tags: vec![],
                    blocks: vec![NoteBlock::Paragraph {
                        id: "fp1".into(),
                        text: "Body text".into(),
                    }],
                },
                dek: None,
            }]);
            store.notebook.vault_stage.set(NotebookVaultStage::Unlocked);
            store.notebook.active_note_id.set(Some(nid));
            store.notebook.mobile_detail_open.set(true);
            view()
                .relative()
                .size_full()
                .child(crate::notebook_view::notebook_pane_view(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileFolderChipFixture>());
        mcfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileFolderChipFixture");
        mapp.wait_for("id:nb-doc-folder-chip-pill")
            .expect("mobile folder chip pill mounted");
        let hit_b = mapp
            .screen()
            .layout("id:nb-doc-folder-chip")
            .unwrap()
            .unwrap()
            .bounds;
        let pill_b = mapp
            .screen()
            .layout("id:nb-doc-folder-chip-pill")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            hit_b.size.height.0 >= 44.0 - 0.5,
            "mobile folder chip outer touch hit-box must be >= 44pt, got {}",
            hit_b.size.height.0
        );
        assert!(
            pill_b.size.height.0 <= 28.0 + 0.5,
            "mobile folder chip visible pill must stay compact (<= 28pt), got {}",
            pill_b.size.height.0
        );
        assert!(
            pill_b.origin.x.0 + pill_b.size.width.0 <= 320.5,
            "mobile folder chip pill must stay inside 320pt narrow viewport (got {pill_b:?})"
        );

        // Navigate back to mobile home list -> verify `nb-m-folders-see-all` appears for 4+ root folders
        mapp.press("id:rail-mobile-back")
            .expect("back to mobile notebook home");
        mapp.wait_for("id:nb-m-folders-see-all")
            .expect("see-all footer row rendered when > 3 root folders exist");
        mapp.press("id:nb-m-folders-see-all")
            .expect("open All Folders screen from see-all footer");
        mapp.wait_for("id:nb-m-folders-screen")
            .expect("All Folders screen opened");

        // 2. Desktop (1280x800): verify folder popover mounts reactively & truncates long nested folder name cleanly.
        #[component]
        fn DesktopFolderPopoverFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let f_root = Uuid::from_u128(0x9903_0001);
            let f_child = Uuid::from_u128(0x9903_0002);
            let nid = Uuid::from_u128(0x9903_0100);
            let ws_id = store.active_workspace_id.get_untracked();
            let owner_id = store
                .current_user_id
                .get_untracked()
                .unwrap_or_else(Uuid::new_v4);
            let now = chrono::Utc::now();
            let mk_f = |id: Uuid, parent: Option<Uuid>, name: &str, color: NotebookFolderColor| {
                DecryptedNotebookFolder {
                    id,
                    workspace_id: ws_id,
                    owner_id,
                    parent_folder_id: parent,
                    sort_order: 0,
                    version: 1,
                    created_at: now,
                    updated_at: now,
                    payload: FolderPlaintextPayload {
                        name: name.into(),
                        color,
                    },
                }
            };
            store.notebook.folders.set(vec![
                mk_f(f_root, None, "ProductSpecs", NotebookFolderColor::Tide),
                mk_f(
                    f_child,
                    Some(f_root),
                    "VeryLongNestedChildFolderNameABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
                    NotebookFolderColor::Emerald,
                ),
            ]);
            store.notebook.notes.set(vec![DecryptedNotebookNote {
                id: nid,
                workspace_id: ws_id,
                owner_id,
                scope: "private".into(),
                channel_id: None,
                archived_channel_id: None,
                folder_id: Some(f_child),
                is_pinned: false,
                is_starred: false,
                is_locked: false,
                unlocked_in_session: true,
                key_epoch: 1,
                version: 1,
                trashed_at: None,
                created_at: now,
                updated_at: now,
                member_count: 1,
                payload: NotePlaintextPayload {
                    title: "Folder Polish Note".into(),
                    tags: vec![],
                    blocks: vec![NoteBlock::Paragraph {
                        id: "fp1".into(),
                        text: "Body text".into(),
                    }],
                },
                dek: None,
            }]);
            store.notebook.vault_stage.set(NotebookVaultStage::Unlocked);
            store.notebook.active_note_id.set(Some(nid));
            view()
                .relative()
                .size_full()
                .child(crate::notebook_view::notebook_pane_view(store))
        }

        let mut dcfg = EngineConfig::new(windowed_root::<DesktopFolderPopoverFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopFolderPopoverFixture");
        dapp.wait_for("id:nb-ed-folder-crumb")
            .expect("desktop folder crumb mounted");
        dapp.press("id:nb-ed-folder-crumb")
            .expect("open desktop folder picker popover");
        dapp.wait_for("id:nb-ed-folder-popover")
            .expect("desktop folder popover mounted");
        let pop_b = dapp
            .screen()
            .layout("id:nb-ed-folder-popover")
            .unwrap()
            .unwrap()
            .bounds;
        let child_row_b = dapp
            .screen()
            .layout(&format!("id:nb-fp-folder-{f_child}"))
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            child_row_b.origin.x.0 + child_row_b.size.width.0
                <= pop_b.origin.x.0 + pop_b.size.width.0 + 0.5,
            "nested long folder row must stay within desktop popover card (row={child_row_b:?}, pop={pop_b:?})"
        );
    }
}
