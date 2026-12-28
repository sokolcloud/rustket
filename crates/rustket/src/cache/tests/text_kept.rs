//! What was typed is not lost, and nothing typed leaves on the saved word on
//! a room's encryption.

use iced::widget::text_editor::{Action, Edit};

use super::*;
use crate::room::composer::Message as Cm;
use crate::room::upload;

impl Live {
    fn text(&self) -> String {
        let rooms = &self.e.s().rooms;
        rooms.get("a").map_or(String::new(), |r| r.composer.text())
    }

    fn write(&mut self, text: &str) {
        let edit = Edit::Paste(Arc::new(text.to_owned()));
        self.compose(Cm::Editor(Action::Edit(edit)));
    }

    fn open(&mut self, rid: &str) {
        let sid = self.e.sid.clone();
        let task = self.e.app.open_room(&sid, rid);
        self.run(task);
        self.update(Message::Noop);
    }

    /// The workspace of a cold start: saved rooms, the session ready, the
    /// first load not in.
    fn saved_rooms(&mut self) {
        self.e.sm().rooms.clear();
        self.e.sm().active_room = None;
        self.e.sm().workspace = Workspace::new();
        assert!(self.e.ws().apply_cached(cached_rooms(&["a", "b"])));
        self.connection(ConnectionState::Connected);
        self.open("a");
        assert!(self.e.s().session.is_some() && self.e.s().workspace.from_cache());
    }

    /// An own message `id` in room `a`, at the server too.
    fn own(&mut self, id: &str, text: &str) {
        let m = serde_json::json!({"_id": id, "rid": "a", "msg": text,
            "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID}});
        self.chat.lock().unwrap().stored.push(m.clone());
        self.e
            .ws()
            .apply_message(serde_json::from_value(m).unwrap());
    }

    /// Whether `text` is in the open composer, behind its edit or in a draft
    /// of room `a`.
    fn at_hand(&self, text: &str) -> bool {
        let draft = self.e.s().workspace.draft("a", None);
        self.text().contains(text) || draft.is_some_and(|d| d.contains(text))
    }

    fn toasts(&self) -> String {
        format!("{:?}", self.e.app.toasts)
    }

    fn upload(&mut self, m: upload::Message) {
        self.compose(Cm::Upload(m));
    }

    fn add_file(&mut self, name: &str, source: upload::Source, size: u64) {
        let file = upload::PendingFile {
            name: name.into(),
            mime: "text/plain".into(),
            size,
            source,
            thumb: None,
            error: None,
        };
        self.upload(upload::Message::Loaded(vec![file]));
    }

    /// The one failed upload of room `a`.
    fn failed_file(&self) -> upload::FailedLine {
        let mut all = upload::failed(self.e.sid.as_str(), "a", None);
        assert_eq!(all.len(), 1, "a line to retry");
        all.remove(0)
    }

    fn files_at_rest(&self) -> bool {
        upload::transfers(self.e.sid.as_str(), "a", None).is_empty()
    }

    /// Starts the edit of message `mid` in the open room `rid`.
    fn edit(&mut self, rid: &str, mid: &str) {
        let app = &mut self.e.app;
        let s = app.servers.get_mut(&self.e.sid).unwrap();
        let rv = s.rooms.get_mut(rid).unwrap();
        let mut ctx = crate::room::UpdateCtx {
            server_id: &s.id,
            server: &s.url,
            rid,
            workspace: &mut s.workspace,
            session: s.session.as_ref(),
            images: &app.images,
            prefs: &app.config.ui,
        };
        let edit = crate::room::ComposeIntent::Edit(mid.into());
        let _ = rv.composer.intent(edit, &mut ctx);
    }

    fn kept(&self, rid: &str) -> Vec<String> {
        let kept = self.e.s().workspace.kept_edits_of(rid, None);
        kept.map(|k| k.text.clone()).collect()
    }

    /// Types the command `line` and presses Enter until it went: the server's
    /// list of commands comes first.
    async fn command(&mut self, line: &str) {
        self.write(line);
        let end = tokio::time::Instant::now() + WAIT;
        loop {
            self.compose(Cm::Send);
            if self.text().is_empty() {
                return;
            }
            let m = tokio::time::timeout_at(end, self.rx.recv()).await;
            self.update(m.expect("the commands").unwrap());
        }
    }

    /// Waits a while in which `call` must not reach the server.
    async fn no_call(&mut self, call: &str) {
        let end = tokio::time::Instant::now() + Duration::from_millis(400);
        while let Ok(Some(m)) = tokio::time::timeout_at(end, self.rx.recv()).await {
            self.update(m);
        }
        assert_eq!(self.count(call), 0, "{call}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_typed_over_saved_rooms_waits_for_the_load() {
    let mut l = Live::new(&[]).await;
    l.saved_rooms();
    l.send("for the encrypted room");
    l.no_call("send").await;
    assert!(l.waits("for the encrypted room"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_that_fails_keeps_its_text() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().edits.push_back(Answer::Refuse);
    l.own("m1", "first");
    l.compose(Cm::EditLast);
    l.send(" rewritten");
    l.until("refused", |l| {
        l.count("update") == 1 && l.toasts().contains("not")
    })
    .await;
    assert!(l.at_hand("first rewritten"), "{:?}", l.text());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_upload_keeps_its_texts() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().files.push_back(Answer::Refuse);
    let bytes = upload::Source::Bytes(Arc::new(b"data".to_vec()));
    l.add_file("notes.txt", bytes, 4);
    l.upload(upload::Message::Text("two lines".into()));
    l.upload(upload::Message::Send);
    l.until("refused", |l| {
        l.count("file") == 1 && l.toasts().contains("notes.txt")
    })
    .await;
    let line = l.failed_file();
    assert!(line.can_retry && line.has_texts && !line.reason.is_empty());
    assert_eq!(line.name, "notes.txt");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_edit_survives_another_room() {
    let mut l = Live::new(&[]).await;
    l.own("m1", "first");
    l.compose(Cm::EditLast);
    l.write(" more");
    l.open("b");
    l.open("a");
    l.own("m1", "first");
    l.update(Message::Noop);
    assert_eq!(l.text(), "first more");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_command_gives_its_text_back() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().commands.push_back(Answer::Refuse);
    l.command("/topic a rather long topic").await;
    l.until("the command ran", |l| {
        l.count("command") == 1 && !l.e.s().workspace.timeline("a").unwrap().is_empty()
    })
    .await;
    assert!(l.at_hand("/topic a rather long topic"));
}

/// The counter-check of the wait: with the rooms loaded a message goes at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_in_a_loaded_room_goes_at_once() {
    let mut l = Live::new(&[]).await;
    l.send("hello");
    assert!(l.sending("hello"));
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello"]);
}

/// The room is encrypted at the server, and the saved one does not say so: the
/// message goes out encrypted after the load.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_typed_over_saved_rooms_is_encrypted_after_the_load() {
    let mut l = Live::new(&[]).await;
    l.saved_rooms();
    l.send("for the encrypted room");
    l.no_call("send").await;
    load_initial(l.e.ws(), &["a", "b"]);
    let _mgr = start_encrypting(&mut l, false).await;
    l.update(Message::Noop);
    l.until_sent().await;
    let bodies = l.chat.lock().unwrap().bodies.clone();
    assert_eq!(bodies.len(), 1);
    assert!(!bodies[0].contains("for the encrypted room"));
    assert!(bodies[0].contains("e2e"), "{}", bodies[0]);
}

/// What cannot wait is refused over saved rooms, and its text stays.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_that_cannot_wait_goes_over_saved_rooms() {
    use crate::uikit::UiKitMsg;
    let loading = t!("room_composer.not_loaded").into_owned();
    let mut l = Live::new(&[]).await;
    // The server's commands are known.
    l.command("/topic one").await;
    l.until_called("command").await;
    l.saved_rooms();
    l.send("/topic a secret one");
    assert_eq!(l.text(), "/topic a secret one");
    assert!(l.toasts().contains(&loading));
    l.e.app.toasts.clear();

    let button = serde_json::json!({"appId": "app", "actionId": "a", "labelI18n": "l",
        "context": "messageBoxAction"});
    let button = UiKitMsg::Button {
        button: Box::new(serde_json::from_value(button).unwrap()),
        rid: Some("a".into()),
        tmid: None,
        mid: None,
        message: Some("/topic a secret one".into()),
    };
    l.compose(Cm::UiKit(Box::new(button)));
    assert!(l.toasts().contains(&loading));
    l.e.app.toasts.clear();

    l.compose(Cm::Editor(Action::SelectAll));
    l.write(" ");
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" more");
    l.compose(Cm::Send);
    assert_eq!(l.text(), "first more");
    assert!(l.toasts().contains(&loading));
    l.no_call("send").await;
    assert_eq!((l.count("update"), l.count("command")), (0, 1));
}

/// While an edit is saved it stands still, a second Enter asks nothing, and
/// the next edit of the message begins with the new text.
#[tokio::test(flavor = "multi_thread")]
async fn two_edits_of_one_message_in_turn() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().edits.push_back(Answer::Late);
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" second");
    l.compose(Cm::Send);
    l.write(" lost");
    l.compose(Cm::Send);
    assert_eq!(l.text(), "first second");
    l.until_called("update").await;
    l.release();
    l.until("saved", |l| l.text().is_empty()).await;
    l.edit("a", "m1");
    assert_eq!(l.text(), "first second");
    l.write(" third");
    l.compose(Cm::Send);
    l.until("saved", |l| l.text().is_empty()).await;
    assert_eq!(l.stored(), ["first second third"]);
    assert_eq!(l.count("update"), 2);
    assert!(l.kept("a").is_empty());
}

/// An edit that is refused after its room was left waits for the room.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_refused_after_the_room_was_left_is_kept() {
    for (answer, back_first) in [
        (Answer::LateRefuse, false),
        (Answer::LateRefuse, true),
        (Answer::Late, false),
        (Answer::Late, true),
    ] {
        let refused = matches!(answer, Answer::LateRefuse);
        let mut l = Live::new(&[]).await;
        l.chat.lock().unwrap().edits.push_back(answer);
        l.own("m1", "first");
        l.edit("a", "m1");
        l.write(" more");
        l.compose(Cm::Send);
        l.until_called("update").await;
        l.open("b");
        if back_first {
            l.open("a");
            assert_eq!(l.text(), "first more");
            let rv = &l.e.s().rooms["a"];
            assert!(rv.composer.edit_is_saving(), "no second request");
        }
        l.release();
        let kept = t!("room_composer.edit_kept").into_owned();
        if refused {
            l.until("told", |l| {
                l.toasts().contains(&*t!("room_composer.edit_failed"))
            })
            .await;
            assert_eq!(l.toasts().contains(&kept), !back_first);
        } else {
            l.until("saved", |l| l.kept("a").is_empty()).await;
        }
        l.open("a");
        let text = if refused { "first more" } else { "" };
        assert_eq!(l.text(), text, "{refused} {back_first}");
    }
}

/// The answer to an edit after the sign-out brings nothing back.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_answered_after_the_sign_out_is_dropped() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().edits.push_back(Answer::LateRefuse);
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" more");
    l.compose(Cm::Send);
    l.until_called("update").await;
    l.e.sm().reset();
    let sid = l.e.sid.clone();
    let _ = purge(&mut l.e.app, &sid);
    l.release();
    let mut answered = false;
    let end = tokio::time::Instant::now() + WAIT;
    while !answered {
        let m = tokio::time::timeout_at(end, l.rx.recv()).await.unwrap();
        let m = m.unwrap();
        answered = format!("{m:?}").contains("Updated(");
        l.update(m);
    }
    assert!(l.kept("a").is_empty());
    assert!(!l.toasts().contains(&*t!("room_composer.edit_failed")));
}

/// The message of a kept edit was deleted: by an event, or while nobody told.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_edit_of_a_deleted_message_goes() {
    let mut l = Live::new(&[]).await;
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" more");
    l.open("b");
    assert_eq!(l.kept("a"), ["first more"]);
    l.e.ws().apply_message_deleted("a", "m1");
    l.open("a");
    assert_eq!((l.text().as_str(), l.kept("a").len()), ("", 0));

    l.own("m2", "first");
    l.edit("a", "m2");
    l.write(" more");
    l.open("b");
    l.chat.lock().unwrap().stored.clear();
    l.open("a");
    assert_eq!(l.text(), "first more");
    l.until("closed", |l| l.text().is_empty()).await;
    assert!(l.toasts().contains(&*t!("room_composer.edit_deleted")));
    l.open("b");
    assert!(l.kept("a").is_empty());
}

/// A kept edit of an encrypted message is not opened where it would go out
/// readable; it is told once and kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_edit_never_turns_readable() {
    let mut l = Live::new(&[]).await;
    let _mgr = start_encrypting(&mut l, false).await;
    l.own("m1", "first");
    let m = serde_json::json!({"_id": "m1", "rid": "a", "msg": "first", "t": "e2e",
        "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID}});
    let m = serde_json::from_value(m).unwrap();
    l.e.ws().keep_edit(rustket_core::workspace::KeptEdit {
        rid: "a".into(),
        tmid: None,
        mid: "m1".into(),
        text: "typed encrypted".into(),
        sent: None,
        original: "first".into(),
        message: Box::new(m),
        saving: None,
        maybe_saved: false,
        asked: false,
        told: false,
    });
    l.setting("E2E_Enable", false);
    for told in [1, 0] {
        l.e.app.toasts.clear();
        l.open("b");
        l.open("a");
        assert_eq!(l.text(), "");
        assert_eq!(l.kept("a"), ["typed encrypted"]);
        assert_eq!(l.e.app.toasts.len(), told);
    }
}

fn no_disk(l: &Live, text: &str) {
    assert!(l.e.files_with(text).is_empty(), "{text}");
}

/// "Retry" sends the same file with its texts; it can fail and be tried again.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_upload_is_sent_again() {
    let mut l = Live::new(&[]).await;
    let plan = [Answer::Refuse, Answer::Refuse, Answer::Store];
    l.chat.lock().unwrap().files.extend(plan);
    let bytes = upload::Source::Bytes(Arc::new(b"PASTEDBYTES".to_vec()));
    l.add_file("notes.txt", bytes, 11);
    l.upload(upload::Message::Text("two lines".into()));
    l.upload(upload::Message::Send);
    for n in 1..=2 {
        l.until("refused", |l| l.count("file") == n && l.files_at_rest())
            .await;
        let id = l.failed_file().id;
        l.upload(upload::Message::Retry(id));
        // Pressed twice: it runs already.
        l.upload(upload::Message::Retry(id));
    }
    l.until("sent", |l| l.count("confirm") == 1 && l.files_at_rest())
        .await;
    assert!(upload::failed(l.e.sid.as_str(), "a", None).is_empty());
    assert_eq!(l.count("file"), 3);
    let calls = l.chat.lock().unwrap().calls.clone();
    let files = calls.iter().filter(|c| c.starts_with("file"));
    assert!(files.clone().all(|c| c.contains("PASTEDBYTES")));
    let confirm = calls.iter().find(|c| c.starts_with("confirm")).unwrap();
    assert!(confirm.contains("two lines"), "{confirm}");
}

/// A room that began to encrypt between the failure and "Retry" gets the file
/// encrypted, and a sign-out drops what failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_retried_upload_follows_the_room() {
    let mut l = Live::new(&[]).await;
    let plan = [Answer::Refuse, Answer::Store, Answer::Refuse];
    l.chat.lock().unwrap().files.extend(plan);
    let bytes = upload::Source::Bytes(Arc::new(b"PASTEDBYTES".to_vec()));
    l.add_file("notes.txt", bytes.clone(), 11);
    l.upload(upload::Message::Text("typed with it".into()));
    l.upload(upload::Message::Send);
    l.until("refused", |l| l.count("file") == 1 && l.files_at_rest())
        .await;
    let _mgr = start_encrypting(&mut l, false).await;
    l.setting("E2E_Enable_Encrypt_Files", true);
    let id = l.failed_file().id;
    l.upload(upload::Message::Retry(id));
    l.until("sent", |l| l.count("confirm") == 1 && l.files_at_rest())
        .await;
    let calls = l.chat.lock().unwrap().calls.clone();
    let after = calls.iter().skip_while(|c| !c.starts_with("file")).skip(1);
    for c in after {
        for text in ["PASTEDBYTES", "typed with it", "notes.txt"] {
            assert!(!c.contains(text), "{c}");
        }
    }
    no_disk(&l, "typed with it");

    l.add_file("other.txt", bytes, 11);
    l.upload(upload::Message::Send);
    l.until("refused", |l| l.count("file") == 3 && l.files_at_rest())
        .await;
    l.failed_file();
    l.e.sm().reset();
    assert!(upload::failed(l.e.sid.as_str(), "a", None).is_empty());
}

/// A room that began to encrypt while its files go readable: a retry asks for
/// the word of the person, with the file and its texts in the dialog.
#[tokio::test(flavor = "multi_thread")]
async fn a_retried_upload_is_not_sent_readable_unasked() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().files.push_back(Answer::Refuse);
    let bytes = upload::Source::Bytes(Arc::new(b"PASTEDBYTES".to_vec()));
    l.add_file("notes.txt", bytes, 11);
    l.upload(upload::Message::Text("typed with it".into()));
    l.upload(upload::Message::Send);
    l.until("refused", |l| l.count("file") == 1 && l.files_at_rest())
        .await;
    let _mgr = start_encrypting(&mut l, false).await;
    l.setting("E2E_Enable_Encrypt_Files", false);
    l.setting("E2E_Allow_Unencrypted_Messages", true);
    let id = l.failed_file().id;
    l.upload(upload::Message::Retry(id));
    l.upload(upload::Message::Send);
    assert_eq!(l.count("file"), 1, "Enter does not send it");
    assert_eq!(l.failed_file().id, id);
    l.upload(upload::Message::SendReadable);
    assert!(upload::failed(l.e.sid.as_str(), "a", None).is_empty());
    l.until("sent", |l| l.count("confirm") == 1 && l.files_at_rest())
        .await;
    let calls = l.chat.lock().unwrap().calls.clone();
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("confirm") && c.contains("typed with it"))
    );
}

/// A file from the disk is read again: one that changed is said once, one that
/// is gone each time.
#[tokio::test(flavor = "multi_thread")]
async fn a_retried_file_is_read_again() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().files.push_back(Answer::Refuse);
    let path = l.e.tmp.path().join("notes.txt");
    std::fs::write(&path, b"before").unwrap();
    l.add_file("notes.txt", upload::Source::Path(path.clone()), 6);
    l.upload(upload::Message::Send);
    l.until("refused", |l| l.count("file") == 1 && l.files_at_rest())
        .await;
    std::fs::remove_file(&path).unwrap();
    for _ in 0..2 {
        let id = l.failed_file().id;
        l.upload(upload::Message::Retry(id));
        l.until("gone", |l| l.files_at_rest()).await;
        let gone = t!("room_composer.upload.file_gone").into_owned();
        assert_eq!(l.failed_file().reason, gone);
    }
    std::fs::write(&path, b"another one").unwrap();
    let id = l.failed_file().id;
    l.upload(upload::Message::Retry(id));
    l.until("changed", |l| l.files_at_rest()).await;
    let changed = t!("room_composer.upload.file_changed").into_owned();
    assert_eq!(l.failed_file().reason, changed);
    assert_eq!(l.count("file"), 1);
    let id = l.failed_file().id;
    l.upload(upload::Message::Retry(id));
    l.until("sent", |l| l.count("confirm") == 1 && l.files_at_rest())
        .await;
    let calls = l.chat.lock().unwrap().calls.clone();
    assert!(calls.iter().any(|c| c.contains("another one")));
    // "Discard" drops a failed one only.
    l.chat.lock().unwrap().files.push_back(Answer::Refuse);
    l.add_file("notes.txt", upload::Source::Path(path), 11);
    l.upload(upload::Message::Send);
    l.until("refused", |l| l.count("file") == 3 && l.files_at_rest())
        .await;
    let id = l.failed_file().id;
    l.upload(upload::Message::Discard(id));
    assert!(upload::failed(l.e.sid.as_str(), "a", None).is_empty());
}

/// The line of a command that failed stands in front of what was typed since,
/// in the open composer or in the draft of the room that was left; a command
/// that ran, and one answered after the sign-out, give nothing back.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_command_stands_in_front_of_later_text() {
    for left in [false, true] {
        let mut l = Live::new(&[]).await;
        l.chat
            .lock()
            .unwrap()
            .commands
            .push_back(Answer::LateRefuse);
        l.command("/topic new one").await;
        l.until_called("command").await;
        l.write("typed since");
        if left {
            l.open("b");
        }
        l.release();
        let whole = "/topic new one\ntyped since";
        l.until("given back", |l| {
            l.e.s().workspace.draft("a", None) == Some(whole)
        })
        .await;
        if left {
            l.open("a");
        }
        assert_eq!(l.text(), whole);
    }
    let mut l = Live::new(&[]).await;
    l.command("/topic done").await;
    l.until_called("command").await;
    l.no_call("send").await;
    assert_eq!((l.text().as_str(), l.at_hand("/topic")), ("", false));

    let mut l = Live::new(&[]).await;
    l.chat
        .lock()
        .unwrap()
        .commands
        .push_back(Answer::LateRefuse);
    l.command("/topic new one").await;
    l.until_called("command").await;
    l.e.sm().reset();
    l.release();
    l.no_call("send").await;
    load_initial(l.e.ws(), &["a", "b"]);
    assert!(l.e.s().workspace.draft("a", None).is_none());
}

/// Any order of typing, saving, answers, Esc and other rooms: an edit's text is
/// in its composer or among the kept edits of its room until it is saved or
/// cancelled, and in no other room.
#[tokio::test(flavor = "multi_thread")]
async fn no_edit_is_lost_or_shown_elsewhere_on_any_way() {
    use std::collections::BTreeMap;
    const MIDS: [(&str, &str); 3] = [("a", "m1"), ("a", "m2"), ("b", "m3")];
    let mut l = Live::new(&[]).await;
    // Nothing answers by itself: the walk does.
    l.e.sm().session = None;
    let put = |l: &mut Live, rid: &str, mid: &str, text: &str| {
        let m = serde_json::json!({"_id": mid, "rid": rid, "msg": text,
            "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID}});
        let m: RcMessage = serde_json::from_value(m).unwrap();
        l.e.ws().apply_message(m.clone());
        Box::new(m)
    };
    let mut seen = [0_usize; 6];
    for seed in 0..100_u64 {
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move |n: u64| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng >> 11) % n
        };
        // The text each message should still have somewhere, and what the
        // requests under way carry.
        let mut owed: BTreeMap<&str, String> = BTreeMap::new();
        let mut server: BTreeMap<&str, String> = BTreeMap::new();
        let mut asked: Vec<(u64, &str, String)> = Vec::new();
        l.e.sm().workspace.take_kept_edits();
        l.e.sm().rooms.clear();
        l.e.sm().active_room = None;
        for (_, mid) in MIDS {
            server.insert(mid, format!("{seed}-{mid}"));
        }
        let mut here = "a";
        l.open(here);
        for step in 0..60 {
            for (rid, mid) in MIDS {
                put(&mut l, rid, mid, &server[mid]);
            }
            let compose = |l: &mut Live, m: Cm| {
                let (sid, epoch) = (l.e.sid.clone(), l.e.s().generation);
                let m = crate::room::Message::Composer(m);
                let _ = l.e.app.update(Message::Room(sid, epoch, here.into(), m));
            };
            let open = |l: &Live, here: &str| {
                let c = &l.e.s().rooms[here].composer;
                let mid = c.editing_mid().map(str::to_owned);
                (mid, c.edit_is_saving(), c.text())
            };
            let (editing, saving, _) = open(&l, here);
            let editing = editing.and_then(|e| MIDS.iter().find(|m| m.1 == e));
            match (next(8), editing) {
                (0 | 1, None) | (0, Some(_)) => {
                    let of_room: Vec<_> = MIDS.iter().filter(|m| m.0 == here).collect();
                    let mid = of_room[next(of_room.len() as u64) as usize].1;
                    l.edit(here, mid);
                    if let Some(text) = owed.get(mid) {
                        assert_eq!(&open(&l, here).2, text, "{seed} {step}");
                    }
                }
                (1..=3, Some((_, mid))) if !saving => {
                    compose(
                        &mut l,
                        Cm::Editor(Action::Edit(Edit::Paste(Arc::new(format!(
                            " {mid}.{step}"
                        ))))),
                    );
                    owed.insert(mid, open(&l, here).2);
                    seen[0] += 1;
                }
                (4, Some((_, mid))) if !saving && owed.contains_key(mid) => {
                    compose(&mut l, Cm::Send);
                    let kept = l.e.s().workspace.kept_edits_of(here, None);
                    let n = kept.filter(|k| k.mid == *mid).find_map(|k| k.saving);
                    asked.push((n.expect("a request"), mid, owed[mid].clone()));
                    seen[1] += 1;
                }
                (5, Some((_, mid))) => {
                    compose(&mut l, Cm::CancelEdit);
                    if !saving {
                        owed.remove(mid);
                        seen[2] += 1;
                    }
                }
                (6, _) => {
                    here = if here == "a" { "b" } else { "a" };
                    l.open(here);
                    seen[3] += 1;
                }
                (7, _) if !asked.is_empty() => {
                    let i = next(asked.len() as u64) as usize;
                    let (n, mid, text) = asked.remove(i);
                    let rid = MIDS.iter().find(|m| m.1 == mid).unwrap().0;
                    let r = if next(2) == 0 {
                        server.insert(mid, text);
                        owed.remove(mid);
                        seen[4] += 1;
                        Ok(put(&mut l, rid, mid, &server[mid]))
                    } else {
                        seen[5] += 1;
                        Err(rocketchat::Error::Timeout("test").into())
                    };
                    let (sid, epoch) = (l.e.sid.clone(), l.e.s().generation);
                    let m = crate::room::Message::Composer(Cm::Updated(n, r));
                    let _ = l.e.app.update(Message::Room(sid, epoch, rid.into(), m));
                }
                _ => {}
            }
            let (editing, _, text) = open(&l, here);
            for (rid, mid) in MIDS {
                let kept = l.e.s().workspace.kept_edits_of(rid, None);
                let kept = kept
                    .filter(|k| k.mid == mid)
                    .any(|k| owed.get(mid) == Some(&k.text));
                let shown = editing.as_deref() == Some(mid);
                if let Some(owed) = owed.get(mid) {
                    assert!(kept || shown && &text == owed, "{seed} {step} {mid}");
                }
                let elsewhere =
                    l.e.s()
                        .workspace
                        .kept_edits_of(if rid == "a" { "b" } else { "a" }, None);
                assert!(!elsewhere.into_iter().any(|k| k.text.contains(mid)));
                if !shown {
                    assert!(!text.contains(mid), "{seed} {step}: {text}");
                }
            }
        }
    }
    assert!(seen.iter().all(|n| *n > 50), "{seen:?}");
}

impl Live {
    fn add_pasted(&mut self, text: &str) {
        let bytes = upload::Source::Bytes(Arc::new(b"PASTEDBYTES".to_vec()));
        self.add_file("notes.txt", bytes, 11);
        self.upload(upload::Message::Text(text.into()));
        self.upload(upload::Message::Send);
    }

    /// Whether a request so far held `text`.
    fn said(&self, text: &str) -> bool {
        let chat = self.chat.lock().unwrap();
        chat.calls.iter().any(|c| c.contains(text))
    }

    async fn until_failed(&mut self, files: usize) {
        self.until("refused", |l| l.count("file") == files && l.files_at_rest())
            .await;
    }

    fn told(&self, key: &str) -> bool {
        self.toasts().contains(&*t!(key))
    }
}

/// A file accepted while the room encrypts is not sent readable by "Retry",
/// however the room stopped encrypting and whatever was agreed since. It goes
/// out encrypted once the room encrypts again.
#[tokio::test(flavor = "multi_thread")]
async fn a_sealed_file_never_goes_out_readable() {
    for off in [Off::Room, Off::Server, Off::Key] {
        let mut l = Live::new(&[]).await;
        l.chat.lock().unwrap().files.push_back(Answer::Refuse);
        let _mgr = start_encrypting(&mut l, true).await;
        l.setting("E2E_Enable_Encrypt_Files", true);
        l.add_pasted("typed with it");
        l.until_failed(1).await;
        switch_off(&mut l, off).await;
        for _ in 0..2 {
            l.e.app.toasts.clear();
            let id = l.failed_file().id;
            l.upload(upload::Message::Retry(id));
            assert!(l.told("room_composer.upload.only_encrypted"), "{off:?}");
            assert!(
                !l.e.s().rooms["a"].composer.is_upload_dialog_open(),
                "{off:?}"
            );
        }
        assert!(l.failed_file().has_texts, "to be copied");
        l.no_call("confirm").await;
        assert_eq!(l.count("file"), 1, "{off:?}");
        match off {
            Off::Room => l.encrypt_room(),
            Off::Server => l.setting("E2E_Enable", true),
            Off::Key => continue,
        }
        let id = l.failed_file().id;
        l.upload(upload::Message::Retry(id));
        l.until("sent", |l| l.count("confirm") == 1 && l.files_at_rest())
            .await;
        assert!(!l.said("PASTEDBYTES") && !l.said("typed with it"));
    }
}

/// The dialog under the warning is closed: the failed file and its texts are
/// still there. Sent from it, the line goes.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_that_is_not_confirmed_keeps_the_file() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().files.push_back(Answer::Refuse);
    l.add_pasted("two long lines");
    l.until_failed(1).await;
    let _mgr = start_encrypting(&mut l, false).await;
    l.setting("E2E_Enable_Encrypt_Files", false);
    l.setting("E2E_Allow_Unencrypted_Messages", true);
    type Way = fn(&mut Live);
    let ways: [Way; 3] = [
        |l| l.upload(upload::Message::Close),
        |l| l.upload(upload::Message::Skip),
        |l| {
            l.open("b");
            l.open("a");
        },
    ];
    for way in ways {
        let line = l.failed_file();
        l.upload(upload::Message::Retry(line.id));
        assert!(l.e.s().rooms["a"].composer.is_upload_dialog_open());
        way(&mut l);
        assert!(!l.e.s().rooms["a"].composer.is_upload_dialog_open());
        assert_eq!(l.failed_file(), line);
    }
    let id = l.failed_file().id;
    l.upload(upload::Message::Retry(id));
    l.upload(upload::Message::SendReadable);
    assert!(upload::failed(l.e.sid.as_str(), "a", None).is_empty());
    l.until("sent", |l| l.count("confirm") == 1 && l.files_at_rest())
        .await;
    assert!(l.said("two long lines"));
    assert_eq!(l.count("file"), 2);
}

/// A readable message was being edited when its room began to encrypt: the text
/// is in the message field, from where it goes out encrypted.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_edit_of_a_room_that_encrypts_now_is_in_the_field() {
    let mut l = Live::new(&[]).await;
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" a long paragraph");
    l.open("b");
    let _mgr = start_encrypting(&mut l, false).await;
    l.e.app.toasts.clear();
    l.open("a");
    assert_eq!(l.text(), "first a long paragraph");
    assert!(l.told("room_composer.edit_to_field"));
    assert!(l.kept("a").is_empty());
    no_disk(&l, "a long paragraph");
    l.compose(Cm::Send);
    l.until_sent().await;
    let bodies = l.chat.lock().unwrap().bodies.clone();
    assert!(!bodies[0].contains("a long paragraph") && bodies[0].contains("e2e"));
}

/// Where the message can not be edited now, the text is not promised for the
/// next visit: it is copied or dropped below the messages, and open again when
/// the room takes edits.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_edit_of_a_room_that_takes_none_is_at_hand() {
    let mut l = Live::new(&[]).await;
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" more");
    l.open("b");
    let archive = |l: &mut Live, archived: bool| {
        let mut r = room("a");
        r.archived = Some(archived);
        l.e.ws().apply_room(Change::Updated, r);
    };
    archive(&mut l, true);
    l.e.app.toasts.clear();
    l.open("a");
    assert!(l.told("room_composer.edit_kept_here"));
    assert!(!l.told("room_composer.edit_kept"));
    assert_eq!((l.text().as_str(), l.kept("a").len()), ("", 1));
    l.open("b");
    archive(&mut l, false);
    l.open("a");
    assert_eq!(l.text(), "first more");
    l.open("b");
    archive(&mut l, true);
    l.open("a");
    l.compose(Cm::DiscardKept("m1".into()));
    assert!(l.kept("a").is_empty());
}

/// Enter on an edit that was opened again waits for the server's copy of the
/// message: a change made elsewhere is said before it is replaced.
#[tokio::test(flavor = "multi_thread")]
async fn a_reopened_edit_is_saved_after_its_message_was_read() {
    let mut l = Live::new(&[]).await;
    l.own("m1", "first");
    for elsewhere in [true, false] {
        l.edit("a", "m1");
        l.write(" mine");
        let text = l.text();
        l.open("b");
        if elsewhere {
            l.chat.lock().unwrap().stored[0]["msg"] = "changed on the phone".into();
        }
        let updates = l.count("update");
        l.chat.lock().unwrap().looks.push_back(Look::Late);
        l.open("a");
        l.e.app.toasts.clear();
        l.compose(Cm::Send);
        l.write(" lost");
        l.compose(Cm::Send);
        assert!(l.e.s().rooms["a"].composer.edit_is_saving());
        assert_eq!((l.text(), l.count("update")), (text.clone(), updates));
        l.release();
        if elsewhere {
            l.until("told", |l| l.told("room_composer.edit_changed"))
                .await;
            assert_eq!((l.text(), l.count("update")), (text.clone(), updates));
            assert!(!l.e.s().rooms["a"].composer.edit_is_saving());
            l.compose(Cm::Send);
        }
        l.until("saved", |l| l.text().is_empty()).await;
        assert_eq!(l.stored(), [text]);
        assert_eq!(l.count("update"), updates + 1);
    }
}

/// The room is left while that wait goes on: nothing is saved, which is told,
/// and the text is open again on the next visit. After Esc nothing is told.
#[tokio::test(flavor = "multi_thread")]
async fn a_reopened_edit_left_before_its_message_was_read() {
    for esc in [false, true] {
        let mut l = Live::new(&[]).await;
        l.own("m1", "first");
        l.edit("a", "m1");
        l.write(" mine");
        l.open("b");
        l.chat.lock().unwrap().looks.push_back(Look::Late);
        l.open("a");
        l.compose(Cm::Send);
        if esc {
            l.compose(Cm::CancelEdit);
        }
        l.open("b");
        l.e.app.toasts.clear();
        l.until_called("get").await;
        l.release();
        if esc {
            l.no_call("update").await;
            assert!(!l.told("room_composer.edit_failed"));
            assert!(l.kept("a").is_empty());
        } else {
            l.until("told", |l| l.told("room_composer.edit_kept")).await;
            assert!(l.told("room_composer.edit_failed"));
            l.open("a");
            assert_eq!(l.text(), "first mine");
        }
        assert_eq!(l.count("update"), 0);
    }
}

/// An edit that arrived although its answer was lost is taken back by typing
/// the first text again; after a refusal there is nothing to take back.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_whose_answer_was_lost_can_be_taken_back() {
    for (answer, left) in [
        (Answer::Reset, false),
        (Answer::Reset, true),
        (Answer::Refuse, false),
    ] {
        let lost = matches!(answer, Answer::Reset);
        let mut l = Live::new(&[]).await;
        l.own("m1", "first");
        l.edit("a", "m1");
        l.write(" wrong");
        l.chat.lock().unwrap().edits.push_back(answer);
        l.compose(Cm::Send);
        l.until("failed", |l| l.told("room_composer.edit_failed"))
            .await;
        if lost {
            // It had arrived.
            l.chat.lock().unwrap().stored[0]["msg"] = "first wrong".into();
        }
        l.compose(Cm::Editor(Action::SelectAll));
        l.write("first");
        if left {
            l.open("b");
            l.open("a");
            assert_eq!(l.text(), "first");
        }
        l.compose(Cm::Send);
        if left {
            // The server's copy says something else than the edit began with.
            l.until("told", |l| l.told("room_composer.edit_changed"))
                .await;
            l.compose(Cm::Send);
        }
        l.until("closed", |l| l.text().is_empty()).await;
        assert_eq!(l.stored(), ["first"]);
        assert_eq!(l.count("update"), if lost { 2 } else { 1 });
    }
}

/// The server signs the person out: a kept edit and a failed upload are named
/// among what went.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_by_the_server_names_edits_and_files() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().files.push_back(Answer::Refuse);
    l.add_pasted("two long lines");
    l.until_failed(1).await;
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" mine");
    l.e.app.toasts.clear();
    l.event(rocketchat::SessionEvent::LoggedOut {
        reason: "force_logout".into(),
    });
    let list = format!(
        "{}{}{}",
        t!("scheduled.lost_edits", count = 1),
        t!("scheduled.lost_separator"),
        t!("scheduled.lost_files", count = 1)
    );
    assert!(l.toasts().contains(&list), "{}", l.toasts());
    assert!(l.kept("a").is_empty());
}

/// The load no longer has the room of a message that waited for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_for_a_room_that_is_gone_is_told() {
    let mut l = Live::new(&[]).await;
    l.saved_rooms();
    l.send("for a room that is gone");
    assert!(l.waits("for a room that is gone"));
    load_initial(l.e.ws(), &["b"]);
    l.update(Message::Noop);
    assert!(l.told("scheduled.unsent_dropped_title"), "{}", l.toasts());
    l.e.app.toasts.clear();
    l.update(Message::Noop);
    assert!(!l.told("scheduled.unsent_dropped_title"), "once");
    l.no_call("send").await;
}

impl Live {
    fn change_room(&mut self, change: fn(&mut Room)) {
        let mut r = room("a");
        change(&mut r);
        self.e.ws().apply_room(Change::Updated, r);
    }

    fn change_sub(&mut self, change: fn(&mut rocketchat::models::Subscription)) {
        let mut s = sub("a", 0);
        change(&mut s);
        self.e.ws().apply_subscription(Change::Updated, s);
    }

    /// The one kept edit of room `a` is of a message too old to be edited.
    fn pass_the_limit_of_edits(&mut self) {
        let setting = rocketchat::models::Setting {
            id: "Message_AllowEditing_BlockEditInMinutes".into(),
            value: 5.into(),
            ..Default::default()
        };
        self.e.ws().apply_setting(Change::Updated, setting);
        let kept = self.e.s().workspace.kept_edits_of("a", None).next();
        let mut kept = kept.unwrap().clone();
        let now = RcDate::now().0.timestamp_millis();
        kept.message.ts = RcDate::from_millis(now - 3_600_000);
        self.e.ws().apply_message((*kept.message).clone());
        self.e.ws().keep_edit(kept);
    }
}

/// No field is drawn where nothing may be written: an edit whose time is over
/// stays below the messages, and goes into the field once there is one.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_edit_goes_into_no_field_that_is_not_drawn() {
    use rustket_core::permissions::{PostBlock, post_block};
    type Close = fn(&mut Live);
    let ways: [(PostBlock, Close); 6] = [
        (PostBlock::Archived, |l| {
            l.change_room(|r| r.archived = Some(true))
        }),
        (PostBlock::ReadOnly, |l| {
            l.change_room(|r| r.ro = Some(true))
        }),
        (PostBlock::Muted, |l| {
            l.change_room(|r| r.muted = Some(vec![UID.into()]));
        }),
        (PostBlock::Blocked, |l| {
            l.change_sub(|s| s.blocked = Some(true))
        }),
        (PostBlock::Blocker, |l| {
            l.change_sub(|s| s.blocker = Some(true))
        }),
        (PostBlock::NotSubscribed, |l| {
            l.e.ws().apply_subscription(Change::Removed, sub("a", 0));
            l.change_room(|_| {});
        }),
    ];
    for (block, close) in ways {
        let mut l = Live::new(&[]).await;
        l.own("m1", "first");
        l.edit("a", "m1");
        l.write(" a long paragraph");
        l.open("b");
        l.pass_the_limit_of_edits();
        close(&mut l);
        assert_eq!(post_block(&l.e.s().workspace, "a"), Some(block));
        l.e.app.toasts.clear();
        l.open("a");
        assert!(l.told("room_composer.edit_kept_here"), "{block:?}");
        assert!(!l.told("room_composer.edit_to_field"), "{block:?}");
        assert_eq!(l.text(), "", "{block:?}");
        assert_eq!(l.kept("a"), ["first a long paragraph"], "{block:?}");
        l.open("b");
        l.change_room(|_| {});
        l.change_sub(|_| {});
        l.open("a");
        assert_eq!(l.text(), "first a long paragraph", "{block:?}");
        assert!(l.told("room_composer.edit_to_field"), "{block:?}");
        assert!(l.kept("a").is_empty(), "{block:?}");
    }
}

/// The server's copy of the message cannot be read, or not understood: Enter
/// says so and saves nothing, the next one saves.
#[tokio::test(flavor = "multi_thread")]
async fn a_reopened_edit_whose_message_is_not_known_is_saved_by_a_second_enter() {
    for unreadable in [false, true] {
        let mut l = Live::new(&[]).await;
        l.own("m1", "first");
        l.edit("a", "m1");
        l.write(" mine");
        l.open("b");
        {
            let mut chat = l.chat.lock().unwrap();
            chat.stored[0]["msg"] = "changed on the phone".into();
            if unreadable {
                chat.stored[0]["t"] = "e2e".into();
            } else {
                chat.looks.push_back(Look::BadGateway);
            }
        }
        l.open("a");
        l.e.app.toasts.clear();
        l.compose(Cm::Send);
        l.until("told", |l| {
            l.told("room_composer.edit_unchecked") || l.count("update") > 0
        })
        .await;
        l.no_call("update").await;
        assert!(l.told("room_composer.edit_failed"));
        assert_eq!(l.text(), "first mine");
        assert!(!l.e.s().rooms["a"].composer.edit_is_saving());
        l.compose(Cm::Send);
        l.until("saved", |l| l.text().is_empty()).await;
        assert_eq!(
            (l.stored(), l.count("update")),
            (vec!["first mine".into()], 1)
        );
    }
}

/// A failed file that changed on the disk is said to have changed also where
/// "Retry" asks in the dialog first.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_file_is_told_through_the_dialog_too() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().files.push_back(Answer::Refuse);
    let path = l.e.tmp.path().join("notes.txt");
    std::fs::write(&path, b"before").unwrap();
    l.add_file("notes.txt", upload::Source::Path(path.clone()), 6);
    l.upload(upload::Message::Send);
    l.until_failed(1).await;
    std::fs::write(&path, b"another one").unwrap();
    let _mgr = start_encrypting(&mut l, false).await;
    l.setting("E2E_Enable_Encrypt_Files", false);
    l.setting("E2E_Allow_Unencrypted_Messages", true);
    let id = l.failed_file().id;
    l.upload(upload::Message::Retry(id));
    assert!(l.e.s().rooms["a"].composer.is_upload_dialog_open());
    l.upload(upload::Message::SendReadable);
    l.until("at rest", Live::files_at_rest).await;
    assert_eq!(l.count("file"), 1);
    let changed = t!("room_composer.upload.file_changed").into_owned();
    assert_eq!(l.failed_file().reason, changed);
    let id = l.failed_file().id;
    l.upload(upload::Message::Retry(id));
    l.until("sent", |l| l.count("confirm") == 1 && l.files_at_rest())
        .await;
    assert!(l.said("another one"));
}
