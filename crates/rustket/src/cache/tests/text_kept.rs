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
        self.intent(rid, crate::room::ComposeIntent::Edit(mid.into()));
    }

    fn intent(&mut self, rid: &str, intent: crate::room::ComposeIntent) {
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
        let _ = rv.composer.intent(intent, &mut ctx);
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

    /// Runs the app for `ms`.
    async fn settle(&mut self, ms: u64) {
        let end = tokio::time::Instant::now() + Duration::from_millis(ms);
        while let Ok(Some(m)) = tokio::time::timeout_at(end, self.rx.recv()).await {
            self.update(m);
        }
    }

    /// Waits a while in which `call` must not reach the server.
    async fn no_call(&mut self, call: &str) {
        self.settle(400).await;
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

/// The field is free while an edit is saved: Enter there sends what stands in
/// it, never the edit again. The next edit of the message begins with the new
/// text.
#[tokio::test(flavor = "multi_thread")]
async fn two_edits_of_one_message_in_turn() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().edits.push_back(Answer::Late);
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" second");
    l.compose(Cm::Send);
    assert_eq!(l.text(), "");
    l.compose(Cm::Send);
    l.write("the next one");
    l.compose(Cm::Send);
    assert_eq!(l.text(), "");
    l.until_called("update").await;
    l.until("sent", |l| l.count("send") == 1).await;
    l.release();
    l.until("saved", |l| l.kept("a").is_empty()).await;
    l.edit("a", "m1");
    assert_eq!(l.text(), "first second");
    l.write(" third");
    l.compose(Cm::Send);
    l.until("saved", |l| l.kept("a").is_empty()).await;
    assert_eq!(l.stored()[0], "first second third");
    assert_eq!(l.count("send"), 1);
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
            assert_eq!(l.text(), "", "the field is free");
            assert_eq!(l.kept("a"), ["first more"]);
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
/// cancelled, and in no other room. What is typed after Enter on an edit is the
/// next message: no answer changes it.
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
    let mut seen = [0_usize; 8];
    for seed in 0..400_u64 {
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
        // The message begun in each room.
        let mut begun: BTreeMap<&str, String> = BTreeMap::new();
        for rid in ["a", "b"] {
            l.e.sm().workspace.set_draft(rid, None, "");
        }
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
                l.e.sm().rooms.get_mut(here).unwrap().composer.rested();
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
            match (next(9), editing) {
                (2 | 8, None) => {
                    let more = format!("next.{step} ");
                    let more = Edit::Paste(Arc::new(more.clone()));
                    compose(&mut l, Cm::Editor(Action::Edit(more)));
                    let text = open(&l, here).2;
                    assert!(text.contains(&format!("next.{step} ")));
                    begun.insert(here, text);
                    seen[6] += usize::from(asked.iter().any(|a| server[a.1] != a.2));
                }
                (3, None) if begun.contains_key(here) => {
                    compose(&mut l, Cm::Editor(Action::SelectAll));
                    compose(&mut l, Cm::Editor(Action::Edit(Edit::Delete)));
                    begun.remove(here);
                }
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
                    assert!(open(&l, here).0.is_none(), "{seed} {step}: closed");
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
                    assert!(!open(&l, here).1, "{seed} {step}: frozen");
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
                    let before = open(&l, here);
                    let _ = l.e.app.update(Message::Room(sid, epoch, rid.into(), m));
                    let after = open(&l, here);
                    let free = before.0.is_none() && before.2.is_empty();
                    if after.0 != before.0 {
                        assert!(free || before.1, "{seed} {step}: taken away");
                        seen[7] += usize::from(free);
                    } else {
                        assert_eq!(after.2, before.2, "{seed} {step}");
                    }
                }
                _ => {}
            }
            let (editing, _, text) = open(&l, here);
            if editing.is_none() {
                let begun = begun.get(here).map_or("", String::as_str);
                assert_eq!(text, begun, "{seed} {step}");
            }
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
        l.e.sm().rooms.get_mut("a").unwrap().composer.hold_clock();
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
            // Pressed before that could be read.
            l.compose_at_once(Cm::Send);
            assert_eq!((l.text(), l.count("update")), (text.clone(), updates));
            assert!(l.kept("a").is_empty());
            l.compose(Cm::Send);
        }
        l.until("saved", |l| l.text().is_empty() && l.kept("a").is_empty())
            .await;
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
        l.until("closed", |l| l.text().is_empty() && l.kept("a").is_empty())
            .await;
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
        // The load knows the room, not the subscription.
        (PostBlock::NotSubscribed, |l| {
            l.e.ws().apply_initial(InitialData {
                me: User {
                    id: UID.into(),
                    username: Some(UID.into()),
                    ..Default::default()
                },
                subscriptions: vec![sub("b", 0)],
                rooms: vec![room("a"), room("b")],
                next_since: RcDate::from_millis(1),
                ..Default::default()
            });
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
        l.e.app.toasts.clear();
        l.open("b");
        if block == PostBlock::NotSubscribed {
            // Such a room goes when it is left.
            let copies = Some("first a long paragraph".to_owned());
            assert_eq!(l.notice().2, copies);
            continue;
        }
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
        l.until("saved", |l| l.text().is_empty() && l.kept("a").is_empty())
            .await;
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

/// The window: what has the focus in it stays from frame to frame.
struct Window {
    cache: iced_runtime::user_interface::Cache,
    renderer: iced::Renderer,
}

impl Window {
    fn new() -> Self {
        Self {
            cache: Default::default(),
            renderer: crate::tree_probe::renderer(),
        }
    }

    fn frame(&mut self, l: &Live, task: Task<Message>, events: &[iced::Event]) -> Vec<Message> {
        let mut messages = Vec::new();
        let mut ui = iced_runtime::user_interface::UserInterface::build(
            l.e.app.view(),
            iced::Size::new(1280.0, 800.0),
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        crate::tree_probe::run_operations(&mut ui, &self.renderer, task);
        let _ = ui.update(
            events,
            iced::mouse::Cursor::Unavailable,
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        self.cache = ui.into_cache();
        messages
    }

    /// Enter is pressed; the app takes what comes of it, and what it does to
    /// the focus is done in its next frame. What was pressed.
    fn enter(&mut self, l: &mut Live) -> Vec<String> {
        let pressed = self.frame(l, Task::none(), &[crate::tree_probe::enter()]);
        let names = pressed.iter().map(|m| format!("{m:?}")).collect();
        for m in pressed {
            let task = l.e.app.update(m);
            self.frame(l, task, &[]);
        }
        names
    }

    /// Focuses the first widget where Enter gives a message with `name`.
    fn focus(&mut self, l: &Live, name: &str) {
        for steps in 1..200 {
            let mut probe = Self::new();
            for _ in 0..steps {
                probe.frame(l, iced::widget::operation::focus_next(), &[]);
            }
            let pressed = probe.frame(l, Task::none(), &[crate::tree_probe::enter()]);
            if pressed.iter().any(|m| format!("{m:?}").contains(name)) {
                *self = Self::new();
                for _ in 0..steps {
                    self.frame(l, iced::widget::operation::focus_next(), &[]);
                }
                return;
            }
        }
        panic!("no {name} by keyboard");
    }
}

fn two_failed(l: &Live) -> Vec<String> {
    for (name, text) in [("a.txt", "text a"), ("b.txt", "text b")] {
        upload::register_failed(l.e.sid.as_str(), "a", name, "why", text);
    }
    failed_names(l)
}

fn failed_names(l: &Live) -> Vec<String> {
    let all = upload::failed(l.e.sid.as_str(), "a", None);
    all.into_iter().map(|f| f.name).collect()
}

/// Enter twice on "Discard" of a failed upload drops that one alone.
#[tokio::test(flavor = "multi_thread")]
async fn enter_twice_discards_one_failed_upload() {
    let mut l = Live::new(&[]).await;
    assert_eq!(two_failed(&l), ["a.txt", "b.txt"]);
    let mut window = Window::new();
    window.focus(&l, "Discard(");
    let first = window.enter(&mut l);
    assert_eq!(failed_names(&l), ["b.txt"], "{first:?}");
    let second = window.enter(&mut l);
    assert_eq!(failed_names(&l), ["b.txt"], "{first:?}, then {second:?}");
}

/// Enter twice on "Retry" sends that file alone. The upload is given up here
/// before its answer, and on a slow machine its file stands among the failed
/// ones again, under a new id: what counts is that the other one never left.
#[tokio::test(flavor = "multi_thread")]
async fn enter_twice_retries_one_failed_upload() {
    let mut l = Live::new(&[]).await;
    let hold = [Answer::Late, Answer::Late];
    l.chat.lock().unwrap().files.extend(hold);
    assert_eq!(two_failed(&l), ["a.txt", "b.txt"]);
    let failed_ids = |l: &Live| {
        let all = upload::failed(l.e.sid.as_str(), "a", None);
        all.into_iter().map(|f| f.id).collect::<Vec<_>>()
    };
    let ids = failed_ids(&l);
    let mut window = Window::new();
    window.focus(&l, "Retry(");
    let first = window.enter(&mut l);
    let left = failed_ids(&l);
    assert!(!left.contains(&ids[0]), "{first:?}: {left:?} of {ids:?}");
    assert!(left.contains(&ids[1]), "{first:?}: {left:?} of {ids:?}");
    let second = window.enter(&mut l);
    let left = failed_ids(&l);
    assert!(left.contains(&ids[1]), "{first:?}, then {second:?}");
}

/// Enter twice on the cross of a quote takes that one away alone.
#[tokio::test(flavor = "multi_thread")]
async fn enter_twice_takes_away_one_quote() {
    let mut l = Live::new(&[]).await;
    for mid in ["m1", "m2", "m3"] {
        l.own(mid, "said");
        l.intent("a", crate::room::ComposeIntent::Quote(mid.into()));
    }
    let quoted = |l: &Live| l.e.s().rooms["a"].composer.quoted().len();
    assert_eq!(quoted(&l), 3);
    let mut window = Window::new();
    window.focus(&l, "RemoveQuote(");
    let first = window.enter(&mut l);
    let second = window.enter(&mut l);
    assert_eq!(quoted(&l), 2, "{first:?}, then {second:?}");
}

/// ... and on the cross of an option of a poll.
#[tokio::test(flavor = "multi_thread")]
async fn enter_twice_takes_away_one_option() {
    use crate::room::composer::poll::Msg;
    let mut l = Live::new(&[]).await;
    l.compose(Cm::OpenPoll);
    l.compose(Cm::Poll(Msg::AddOption));
    l.compose(Cm::Poll(Msg::AddOption));
    for (i, text) in ["one", "two", "three", "four"].into_iter().enumerate() {
        l.compose(Cm::Poll(Msg::Option(i, text.into())));
    }
    let mut window = Window::new();
    window.focus(&l, "RemoveOption(");
    let first = window.enter(&mut l);
    let second = window.enter(&mut l);
    let removes = |pressed: &[String]| pressed.iter().any(|m| m.contains("RemoveOption("));
    assert!(removes(&first) && !removes(&second), "{second:?}");
}

/// Enter twice on "Discard" of a kept edit drops that text alone.
#[tokio::test(flavor = "multi_thread")]
async fn enter_twice_discards_one_kept_edit() {
    let mut l = Live::new(&[]).await;
    for (id, text) in [("m1", "text one"), ("m2", "text two")] {
        let m = serde_json::json!({"_id": id, "rid": "a", "msg": "first",
            "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID}});
        l.e.ws().keep_edit(rustket_core::workspace::KeptEdit {
            rid: "a".into(),
            tmid: None,
            mid: id.into(),
            text: text.into(),
            sent: None,
            original: "first".into(),
            message: Box::new(serde_json::from_value(m).unwrap()),
            saving: None,
            maybe_saved: false,
            asked: false,
            told: true,
        });
    }
    let mut window = Window::new();
    window.focus(&l, "DiscardKept(");
    let first = window.enter(&mut l);
    let left = l.kept("a");
    assert_eq!(left.len(), 1, "{first:?}");
    let second = window.enter(&mut l);
    assert_eq!(l.kept("a"), left, "{first:?}, then {second:?}");
}

/// The line of the last failed upload goes, and those of kept edits take its
/// place: Enter twice drops the file alone.
#[tokio::test(flavor = "multi_thread")]
async fn enter_twice_on_a_file_leaves_the_kept_edit() {
    let mut l = Live::new(&[]).await;
    upload::register_failed(l.e.sid.as_str(), "a", "a.txt", "why", "");
    let m = serde_json::json!({"_id": "m1", "rid": "a", "msg": "first",
        "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID}});
    l.e.ws().keep_edit(rustket_core::workspace::KeptEdit {
        rid: "a".into(),
        tmid: None,
        mid: "m1".into(),
        text: "text one".into(),
        sent: None,
        original: "first".into(),
        message: Box::new(serde_json::from_value(m).unwrap()),
        saving: None,
        maybe_saved: false,
        asked: false,
        told: true,
    });
    let mut window = Window::new();
    window.focus(&l, "Discard(");
    let first = window.enter(&mut l);
    assert_eq!(failed_names(&l), [""; 0], "{first:?}");
    let second = window.enter(&mut l);
    assert_eq!(l.kept("a"), ["text one"], "{first:?}, then {second:?}");
}

/// An upload that was started before fails after the one whose "Discard" has the
/// focus: Enter drops the one it stood on, or none.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_failure_does_not_take_over_the_focus() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().files.push_back(Answer::LateRefuse);
    l.add_pasted("text of the first");
    l.until("on its way", |l| l.count("file") == 1).await;
    upload::register_failed(l.e.sid.as_str(), "a", "b.txt", "why", "text b");
    let mut window = Window::new();
    window.focus(&l, "Discard(");
    l.release();
    l.until("both failed", |l| failed_names(l).len() == 2).await;
    window.frame(&l, Task::none(), &[]);
    assert_eq!(failed_names(&l), ["notes.txt", "b.txt"]);
    let pressed = window.enter(&mut l);
    assert!(
        failed_names(&l).contains(&"notes.txt".to_owned()),
        "dropped the one above: {pressed:?}"
    );
}

/// A waiting message of a room that is gone is told also when the first load
/// is in before the saved messages were read.
#[tokio::test(flavor = "multi_thread")]
async fn a_saved_message_for_a_room_that_is_gone_is_told() {
    for load_first in [false, true] {
        let mut e = Env::new();
        let (mut db, _) = CacheDb::open(&e.dir, UID).unwrap();
        db.write(Batch {
            full: Some(Box::new(cached_rooms(&["a", "b"]))),
            outbox: Some(vec![OutboxEntry {
                message: msg("q1", "a", 5),
                queued: true,
                maybe_sent: false,
                error: None,
                send_at: None,
                scheduled: false,
                reactions: Vec::new(),
            }]),
            ..Default::default()
        })
        .unwrap();
        drop(db);
        if load_first {
            load_initial(e.ws(), &["b"]);
            e.open().await;
        } else {
            e.open().await;
            load_initial(e.ws(), &["b"]);
        }
        for _ in 0..3 {
            let _ = e.app.update(Message::Noop);
        }
        e.flush();
        let told = format!("{:?}", e.app.toasts);
        let held = e.s().workspace.outbox_items().count();
        let on_disk = e.db().load_outbox().map(|o| o.len());
        assert!(
            told.contains(&*t!("scheduled.unsent_dropped_title")),
            "load first {load_first}: not told; in memory {held}, on disk {on_disk:?}"
        );
    }
}

/// What is typed right after Enter on an edit is the next message.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_typed_while_an_edit_is_saved_stays() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().edits.push_back(Answer::Late);
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" second");
    l.compose(Cm::Send);
    l.write("next message");
    l.until_called("update").await;
    let meanwhile = l.text();
    l.release();
    l.until("saved", |l| {
        l.kept("a").is_empty() && !l.e.s().rooms["a"].composer.edit_is_saving()
    })
    .await;
    assert_eq!(l.stored(), ["first second"]);
    assert!(
        l.at_hand("next message"),
        "{meanwhile:?}, then {:?}",
        l.text()
    );
}

/// An edit that is refused while the next message is typed is a line above it:
/// the message is sent by the next Enter, and "Edit" has the text again.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_edit_leaves_what_is_typed() {
    for answer in [Answer::LateRefuse, Answer::Reset] {
        let mut l = Live::new(&[]).await;
        l.chat.lock().unwrap().edits.push_back(answer);
        l.own("m1", "first");
        l.write("begun before");
        l.edit("a", "m1");
        l.write(" second");
        l.compose(Cm::Send);
        l.write(", and on");
        assert_eq!(l.text(), "begun before, and on");
        l.until_called("update").await;
        l.release();
        l.until("told", |l| l.told("room_composer.edit_failed"))
            .await;
        assert!(l.told("room_composer.edit_kept_here"));
        assert_eq!(l.text(), "begun before, and on");
        let texts = crate::tree_probe::texts(l.e.app.view());
        assert!(texts.iter().any(|t| *t == t!("room_composer.edit_unsaved")));
        assert!(texts.iter().any(|t| t == "first second"));
        l.compose(Cm::Send);
        l.until("sent", |l| l.count("send") == 1).await;
        assert_eq!((l.text().as_str(), l.count("update")), ("", 1));
        l.edit("a", "m1");
        assert_eq!(l.text(), "first second");
        assert!(l.kept("a").is_empty(), "one text, in one place");
    }
}

/// Up with an empty field right after Enter: the message has the text that is
/// being saved, not the old one, and no second request goes out for it.
#[tokio::test(flavor = "multi_thread")]
async fn up_after_an_edit_shows_what_is_being_saved() {
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().edits.push_back(Answer::LateRefuse);
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" second");
    l.compose(Cm::Send);
    l.compose(Cm::EditLast);
    assert_eq!(l.text(), "first second");
    assert!(l.e.s().rooms["a"].composer.edit_is_saving());
    l.compose(Cm::Send);
    l.until_called("update").await;
    l.release();
    l.until("told", |l| l.told("room_composer.edit_failed"))
        .await;
    assert_eq!((l.text().as_str(), l.count("update")), ("first second", 1));
    assert!(!l.e.s().rooms["a"].composer.edit_is_saving());
}

/// The line of an edit whose request takes long comes by itself, and goes with
/// the answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_edit_is_shown_until_its_answer() {
    let saving = |l: &Live| {
        let texts = crate::tree_probe::texts(l.e.app.view());
        texts.iter().any(|t| *t == t!("room_composer.saving_edit"))
    };
    let mut l = Live::new(&[]).await;
    l.chat.lock().unwrap().edits.push_back(Answer::Late);
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" second");
    l.compose(Cm::Send);
    assert!(!saving(&l), "not at once");
    l.until("shown", saving).await;
    l.release();
    l.until("saved", |l| l.kept("a").is_empty()).await;
    assert!(!saving(&l));
}

/// The message begun after Enter on an edit goes on after a look into
/// another room while the edit is still being saved.
#[tokio::test(flavor = "multi_thread")]
async fn the_next_message_goes_on_after_another_room() {
    for answer in [Answer::Late, Answer::LateRefuse] {
        let mut l = Live::new(&[]).await;
        l.chat.lock().unwrap().edits.push_back(answer);
        l.own("m1", "first");
        l.edit("a", "m1");
        l.write(" second");
        l.compose(Cm::Send);
        l.write("next");
        l.until_called("update").await;
        l.open("b");
        l.open("a");
        let back = l.text();
        l.write(" message");
        let typed = l.text();
        l.release();
        l.until("answered", |l| {
            !l.e.s().rooms["a"].composer.edit_is_saving()
                && l.e
                    .s()
                    .workspace
                    .kept_edits_of("a", None)
                    .all(|k| k.saving.is_none())
        })
        .await;
        let draft = l.e.s().workspace.draft("a", None).map(str::to_owned);
        assert!(
            l.at_hand("next message"),
            "back: {back:?}, typed: {typed:?}, now: {:?}, draft: {draft:?}",
            l.text()
        );
    }
}

/// The text of an edit that was not saved, once in the field and once in
/// a line above a begun message, when its message is deleted then: it stays, or
/// the person is told.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_edit_and_the_deletion_of_its_message() {
    for begun in ["", "begun before"] {
        let mut l = Live::new(&[]).await;
        l.chat.lock().unwrap().edits.push_back(Answer::Refuse);
        l.own("m1", "first");
        if !begun.is_empty() {
            l.write(begun);
        }
        l.edit("a", "m1");
        l.write(" with many words");
        l.compose(Cm::Send);
        l.until("told", |l| l.told("room_composer.edit_failed"))
            .await;
        l.e.app.toasts.clear();
        l.e.ws().apply_message_deleted("a", "m1");
        l.update(Message::Noop);
        let texts = crate::tree_probe::texts(l.e.app.view());
        let line = texts.iter().any(|t| t == "first with many words");
        let field = l.text() == "first with many words";
        assert!(
            field || line || !l.e.app.toasts.is_empty(),
            "gone without a word; field {:?}, kept {:?}",
            l.text(),
            l.kept("a")
        );
    }
}

impl Live {
    fn in_panel(&mut self, m: crate::room::panel::Message) {
        let (sid, epoch) = (self.e.sid.clone(), self.e.s().generation);
        self.update(Message::Room(
            sid,
            epoch,
            "a".into(),
            crate::room::Message::Panel(m),
        ));
    }

    fn open_thread(&mut self) {
        use crate::room::panel::{Kind, Message as Pm};
        self.in_panel(Pm::Open(Kind::Thread("t1".into())));
        let g = self.e.s().rooms["a"].panel.generation();
        self.in_panel(Pm::Activate(g));
    }

    fn in_thread(&mut self, m: Cm) {
        use crate::room::panel::{BodyMsg, Message as Pm, thread::Msg};
        let g = self.e.s().rooms["a"].panel.generation();
        self.in_panel(Pm::Body(g, BodyMsg::Thread(Msg::Composer(m))));
    }

    fn kept_in_thread(&self) -> Vec<(String, bool, bool)> {
        let kept = self.e.s().workspace.kept_edits_of("a", Some("t1"));
        kept.map(|k| (k.text.clone(), k.saving.is_some(), k.told))
            .collect()
    }
}

/// An edit in a thread that is closed and opened again while it is saved: the
/// refusal reaches the open thread. The text is in its field where nothing
/// stands, and else in a line, also after Esc on the edit shown once more.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_edit_of_a_thread_opened_again() {
    for since in ["", "next", "esc"] {
        let mut l = Live::new(&[]).await;
        l.chat.lock().unwrap().edits.push_back(Answer::LateRefuse);
        l.own("t1", "root");
        let m = serde_json::json!({"_id": "r1", "rid": "a", "tmid": "t1", "msg": "first",
            "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID}});
        l.chat.lock().unwrap().stored.push(m.clone());
        l.open_thread();
        l.e.ws().apply_message(serde_json::from_value(m).unwrap());
        l.update(Message::Noop);
        let paste = |text: &str| Cm::Editor(Action::Edit(Edit::Paste(Arc::new(text.into()))));
        l.in_thread(Cm::EditLast);
        l.in_thread(paste(" more words"));
        l.in_thread(Cm::Send);
        let whole = "first more words".to_owned();
        assert_eq!(l.kept_in_thread(), [(whole.clone(), true, false)]);
        l.until_called("update").await;
        l.in_panel(crate::room::panel::Message::Close);
        assert!(l.e.s().rooms["a"].panel.kind().is_none());
        l.open_thread();
        match since {
            "" => {}
            "esc" => {
                l.in_thread(Cm::EditLast);
                l.in_thread(Cm::CancelEdit);
                l.in_thread(paste("next"));
            }
            text => l.in_thread(paste(text)),
        }
        l.release();
        l.until("told", |l| l.told("room_composer.edit_failed"))
            .await;
        assert!(!l.told("room_composer.edit_kept"), "{since}");
        let texts = crate::tree_probe::texts(l.e.app.view());
        let line = texts.contains(&whole);
        if since.is_empty() {
            assert!(l.kept_in_thread().is_empty(), "open in the field");
        } else {
            assert_eq!(l.kept_in_thread(), [(whole.clone(), false, true)]);
            assert!(line, "{since}: {texts:?}");
        }
        l.in_panel(crate::room::panel::Message::Close);
        l.update(Message::Noop);
        assert_eq!(l.kept_in_thread()[0].0, whole, "{since}");
        let draft = l.e.s().workspace.draft("a", Some("t1"));
        assert_eq!(draft.is_some_and(|d| d == "next"), !since.is_empty());
    }
}

impl Live {
    /// The person was removed from room `rid`, or it was deleted.
    fn removed(&mut self, rid: &str) {
        self.event(rocketchat::SessionEvent::SubscriptionChanged {
            kind: rocketchat::session::ChangeKind::Removed,
            sub: Box::new(sub(rid, 0)),
        });
    }

    /// Title, body and the text to copy of the one notice in the corner.
    fn notice(&self) -> (String, String, Option<String>) {
        let [t] = &self.e.app.toasts[..] else {
            panic!("{}", self.toasts());
        };
        let copies = t.action.as_ref().map(|(label, m)| match m {
            Message::ToastAction(_, m) => match &**m {
                Message::CopyEdits(texts) => {
                    assert_eq!(*label, t!("scheduled.edits_dropped_copy"));
                    texts.0.clone()
                }
                m => panic!("{m:?}"),
            },
            m => panic!("{m:?}"),
        });
        (t.title.clone(), t.body.clone(), copies)
    }
}

/// An edit that goes with its room is told once and can be copied: one kept for
/// later, one open in the room or in its thread; never its text in what a log
/// line could show.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_whose_room_is_gone_is_told() {
    for case in ["kept", "open", "thread"] {
        let mut l = Live::new(&[]).await;
        l.own("m1", "first");
        if case == "thread" {
            l.open_thread();
            let m = serde_json::json!({"_id": "r1", "rid": "a", "tmid": "t1", "msg": "first",
                "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID}});
            l.e.ws().apply_message(serde_json::from_value(m).unwrap());
            l.update(Message::Noop);
            l.in_thread(Cm::EditLast);
            let more = Edit::Paste(Arc::new(" more".into()));
            l.in_thread(Cm::Editor(Action::Edit(more)));
        } else {
            l.edit("a", "m1");
            l.write(" more");
        }
        if case == "kept" {
            l.open("b");
        }
        l.e.app.toasts.clear();
        l.removed("a");
        let body = t!("scheduled.edits_dropped_body", room = "a", count = 1);
        let title = t!("scheduled.edits_dropped_title");
        let copies = Some("first more".to_owned());
        assert_eq!(l.notice(), (title.into(), body.into(), copies), "{case}");
        assert!(!l.toasts().contains("first more"), "{case}");
        assert_eq!(l.e.s().workspace.kept_edits(), 0, "{case}");
        l.e.app.toasts.clear();
        l.update(Message::Noop);
        assert!(l.e.app.toasts.is_empty(), "{case}: once");
    }
}

/// Messages and an edit of one room go in one notice.
#[tokio::test(flavor = "multi_thread")]
async fn messages_and_an_edit_of_a_gone_room_share_a_notice() {
    let mut l = Live::new(&[Answer::Refuse]).await;
    l.own("m1", "first");
    l.send("refused");
    l.until("refused", |l| l.unsent("refused")).await;
    l.edit("a", "m1");
    l.write(" more");
    l.e.app.toasts.clear();
    l.removed("a");
    let unsent = t!("scheduled.unsent_dropped_body", room = "a", count = 1);
    let edits = t!("scheduled.edits_dropped_also", count = 1);
    let title = t!("scheduled.unsent_dropped_title").into_owned();
    let copies = Some("first more".to_owned());
    assert_eq!(l.notice(), (title, format!("{unsent} {edits}"), copies));
}

/// A save that fails after the end of its room promises no later; one that
/// works says nothing.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_refused_after_the_end_of_its_room_is_not_kept() {
    for answer in [Answer::LateRefuse, Answer::Late] {
        let refused = matches!(answer, Answer::LateRefuse);
        let mut l = Live::new(&[]).await;
        l.chat.lock().unwrap().edits.push_back(answer);
        l.own("m1", "first");
        l.edit("a", "m1");
        l.write(" more");
        l.compose(Cm::Send);
        l.until_called("update").await;
        l.e.app.toasts.clear();
        l.removed("a");
        assert!(l.e.app.toasts.is_empty(), "it may arrive");
        l.release();
        l.until("answered", |l| l.e.s().workspace.kept_edits() == 0)
            .await;
        if !refused {
            assert!(l.e.app.toasts.is_empty(), "{}", l.toasts());
            continue;
        }
        let (title, body, copies) = l.notice();
        assert_eq!(title, t!("room_composer.edit_failed"));
        assert!(body.contains(&*t!("room_composer.edit_room_gone", room = "a")));
        assert!(!body.contains(&*t!("room_composer.edit_kept")));
        assert_eq!(copies.as_deref(), Some("first more"));
        assert!(!l.toasts().contains("first more"));
    }
}

/// More rooms than the corner has places for: one notice with every text.
#[tokio::test(flavor = "multi_thread")]
async fn many_rooms_gone_at_once_share_a_notice() {
    let mut l = Live::new(&[]).await;
    l.own("m1", "first");
    l.edit("a", "m1");
    l.write(" more");
    l.open("b");
    let kept = l.e.s().workspace.kept_edits_of("a", None).next();
    let kept = kept.unwrap().clone();
    let rids: Vec<String> = (0..8).map(|i| format!("r{i}")).collect();
    for rid in &rids {
        l.e.ws().apply_subscription(Change::Inserted, sub(rid, 0));
        let (rid, text) = (rid.clone(), format!("text of {rid}"));
        l.e.ws().keep_edit(rustket_core::workspace::KeptEdit {
            rid,
            text,
            ..kept.clone()
        });
    }
    l.e.app.toasts.clear();
    for rid in &rids {
        l.e.ws().apply_subscription(Change::Removed, sub(rid, 0));
    }
    l.update(Message::Noop);
    let (_, body, copies) = l.notice();
    let named = "r0, r1, r2, r3, r4, r5, …";
    let expected = t!("scheduled.edits_dropped_body", room = named, count = 8);
    assert_eq!(body, expected);
    let all: Vec<String> = rids.iter().map(|r| format!("text of {r}")).collect();
    assert_eq!(copies, Some(all.join("\n\n")));
}

/// While the window is hidden a notice with a typed text neither ends nor
/// gives way to others; its time begins once the window is shown.
#[tokio::test(flavor = "multi_thread")]
async fn a_notice_with_a_text_waits_for_the_window() {
    for hidden_first in [true, false] {
        let mut l = Live::new(&[]).await;
        l.own("m1", "first");
        l.edit("a", "m1");
        l.write(" more");
        l.e.app.toasts.clear();
        l.e.app.desktop.hidden = hidden_first;
        l.removed("a");
        l.e.app.desktop.hidden = true;
        let id = l.e.app.toasts[0].id;
        l.update(Message::CloseToast(id));
        for i in 0..5 {
            let _ = l.e.app.toast(BannerKind::Info, format!("{i}"), "");
        }
        let ids = |l: &Live| l.e.app.toasts.iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(&l), [id, id + 3, id + 4, id + 5]);
        l.update(Message::CloseToast(id + 5));
        assert_eq!(ids(&l), [id, id + 3, id + 4], "others end");
        l.e.app.desktop.hidden = false;
        assert!(l.e.app.update(Message::Noop).units() > l.e.app.update(Message::Noop).units());
        assert_eq!(ids(&l)[0], id);
        l.update(Message::CloseToast(id));
        assert_eq!(ids(&l), [id + 3, id + 4]);
    }
}

impl Live {
    /// A file goes out in room `a` and its confirm ends as `answer` says: its
    /// line.
    async fn unconfirmed(&mut self, answer: Answer) -> upload::FailedLine {
        self.chat.lock().unwrap().confirms.push_back(answer);
        self.add_pasted("typed with it");
        self.until("failed", |l| l.count("confirm") == 1 && l.files_at_rest())
            .await;
        self.failed_file()
    }

    /// The files of room `a`, at the server and in its timeline.
    fn posted(&self) -> (usize, usize) {
        let t = self.e.s().workspace.timeline("a").unwrap();
        let shown = t.messages().filter(|m| m.file.is_some()).count();
        (self.chat.lock().unwrap().posted.len(), shown)
    }

    fn no_line(&self) -> bool {
        upload::failed(self.e.sid.as_str(), "a", None).is_empty() && self.files_at_rest()
    }
}

/// A file whose confirm got no answer is looked for before it is sent again,
/// whatever the room says of files by then: there, nothing is uploaded, else it
/// goes out again. One message in all. Seen red without the look (two uploads
/// of a posted file).
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_looks_for_a_file_that_may_be_there() {
    let maybe = || t!("room_composer.upload.maybe_there").into_owned();
    let answers = [
        (Answer::StoreAndReset, 1),
        (Answer::Reset, 2),
        (Answer::BadGateway, 2),
    ];
    for ((answer, files), encrypts) in answers.into_iter().flat_map(|a| [(a, false), (a, true)]) {
        let mut l = Live::new(&[]).await;
        let line = l.unconfirmed(answer).await;
        assert!(line.reason.contains(&maybe()), "{}", line.reason);
        let _mgr = if encrypts {
            let mgr = start_encrypting(&mut l, false).await;
            l.setting("E2E_Enable_Encrypt_Files", true);
            Some(mgr)
        } else {
            None
        };
        l.upload(upload::Message::Retry(line.id));
        l.until("sent", |l| l.no_line() && l.posted().1 > 0).await;
        assert_eq!(l.posted(), (1, 1), "{files} {encrypts}");
        assert_eq!((l.count("file"), l.count("confirm")), (files, files));
        if encrypts && files == 2 {
            let calls = l.chat.lock().unwrap().calls.clone();
            let last = calls.iter().rfind(|c| c.starts_with("confirm")).unwrap();
            assert!(last.contains("e2e") && !last.contains("typed with it"));
        }
    }
}

/// An encrypted file is found by the same look. Seen red without the look.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_looks_for_an_encrypted_file() {
    let mut l = Live::new(&[]).await;
    let _mgr = start_encrypting(&mut l, true).await;
    l.setting("E2E_Enable_Encrypt_Files", true);
    let line = l.unconfirmed(Answer::StoreAndReset).await;
    l.upload(upload::Message::Retry(line.id));
    l.until("found", |l| l.no_line() && l.posted().1 > 0).await;
    assert_eq!((l.count("file"), l.posted()), (1, (1, 1)));
}

/// A look that fails sends nothing and leaves the question open; a clear
/// refusal of the confirm opens none, so nothing is looked for. Seen red with
/// a failed look taken for "not there".
#[tokio::test(flavor = "multi_thread")]
async fn a_look_that_fails_sends_nothing() {
    let maybe = t!("room_composer.upload.maybe_there").into_owned();
    let mut l = Live::new(&[]).await;
    let mut line = l.unconfirmed(Answer::StoreAndReset).await;
    l.chat.lock().unwrap().no_sync = true;
    for _ in 0..2 {
        let looks = l.count("sync");
        l.upload(upload::Message::Retry(line.id));
        l.until("looked", |l| l.count("sync") > looks && l.files_at_rest())
            .await;
        line = l.failed_file();
        assert!(line.reason.contains(&maybe), "{}", line.reason);
    }
    assert_eq!(l.count("file"), 1);

    let mut l = Live::new(&[]).await;
    let line = l.unconfirmed(Answer::Refuse).await;
    assert!(!line.reason.contains(&maybe));
    let looks = l.count("sync");
    l.upload(upload::Message::Retry(line.id));
    l.until("sent", Live::no_line).await;
    assert_eq!((l.count("file"), l.count("sync")), (2, looks));
}

/// The message comes by itself while the line stands: the line goes. Someone
/// else's message with the file's id does not count. Seen red without
/// `upload::arrived`.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_arrives_by_itself_takes_its_line_along() {
    let mut l = Live::new(&[]).await;
    l.unconfirmed(Answer::StoreAndReset).await;
    l.until("the failure told", |l| l.toasts().contains("notes.txt"))
        .await;
    let mut m = l.chat.lock().unwrap().posted[0].clone();
    let mut other = m.clone();
    other["_id"] = "other".into();
    other["u"]["_id"] = "bob".into();
    for (m, stays) in [(other, true), (m.take(), false)] {
        let m = serde_json::from_value(m).unwrap();
        l.e.ws().apply_stream_message(m);
        l.update(Message::Noop);
        assert_eq!(l.no_line(), !stays);
    }
}

/// The message of the first attempt turns up while the file goes out again,
/// after a look that found nothing: told by the stream the upload ends, else a
/// second look before the new confirm finds it. One confirm and one message in
/// all, also of an encrypted file and of one the person sends readable from the
/// dialog. Seen red with the first attempt forgotten.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_arrives_during_its_retry_is_not_posted_twice() {
    for (told, room) in [true, false]
        .into_iter()
        .flat_map(|t| ["plain", "encrypted", "asks"].map(|r| (t, r)))
    {
        let mut l = Live::new(&[]).await;
        let _mgr = match room {
            "encrypted" => {
                let mgr = start_encrypting(&mut l, true).await;
                l.setting("E2E_Enable_Encrypt_Files", true);
                Some(mgr)
            }
            _ => None,
        };
        let line = l.unconfirmed(Answer::Reset).await;
        let mut _asks = None;
        if room == "asks" {
            _asks = Some(start_encrypting(&mut l, false).await);
            l.setting("E2E_Enable_Encrypt_Files", false);
            l.setting("E2E_Allow_Unencrypted_Messages", true);
            let maybe = t!("room_composer.upload.maybe_there");
            assert!(line.reason.contains(&*maybe));
            l.upload(upload::Message::Retry(line.id));
            l.until("looked", |l| l.count("sync") > 0 && l.files_at_rest())
                .await;
            assert!(!l.failed_file().reason.contains(&*maybe));
        }
        l.chat.lock().unwrap().files.push_back(Answer::Late);
        if room == "asks" {
            let id = l.failed_file().id;
            l.upload(upload::Message::Retry(id));
            l.upload(upload::Message::SendReadable);
        } else {
            l.upload(upload::Message::Retry(line.id));
        }
        l.until("sent again", |l| l.count("file") == 2).await;
        assert!(!l.files_at_rest());
        let m = serde_json::json!({"_id": "m-f1", "rid": "a", "msg": "",
            "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID},
            "file": {"_id": "f1", "name": "n"}});
        l.chat.lock().unwrap().posted.push(m.clone());
        if told {
            l.e.ws()
                .apply_stream_message(serde_json::from_value(m).unwrap());
            l.update(Message::Noop);
            assert!(l.no_line(), "{room}");
        }
        l.release();
        l.until("over", |l| l.no_line() && l.posted().1 > 0).await;
        l.settle(200).await;
        assert_eq!((l.posted(), l.count("confirm")), ((1, 1), 1), "{room}");
    }
}

/// The second attempt's answer is lost as well: its own file is looked for.
/// Seen red with the first attempt's file alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_looks_for_the_file_of_every_attempt() {
    let mut l = Live::new(&[]).await;
    let mut line = l.unconfirmed(Answer::Reset).await;
    l.chat
        .lock()
        .unwrap()
        .confirms
        .push_back(Answer::StoreAndReset);
    l.upload(upload::Message::Retry(line.id));
    l.until("failed", |l| l.count("confirm") == 2 && l.files_at_rest())
        .await;
    line = l.failed_file();
    l.upload(upload::Message::Retry(line.id));
    l.until("found", |l| l.no_line() && l.posted().1 > 0).await;
    assert_eq!((l.count("file"), l.posted()), (2, (1, 1)));
}

/// A pasted picture that is not kept any more is still looked for while it may
/// be there; only once it is not does the line ask to add it again. Nothing is
/// uploaded. Seen red without the retry of such a line.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_picture_is_still_looked_for() {
    for (answer, there) in [(Answer::StoreAndReset, true), (Answer::Reset, false)] {
        let dropped = t!("room_composer.upload.picture_dropped").into_owned();
        let maybe = t!("room_composer.upload.maybe_there").into_owned();
        let mut l = Live::new(&[]).await;
        let id = l.unconfirmed(answer).await.id;
        upload::drop_picture(id);
        let line = l.failed_file();
        assert!(line.can_retry && line.reason.contains(&maybe));
        assert!(!line.reason.contains(&dropped));
        l.upload(upload::Message::Retry(id));
        l.until("looked", |l| l.count("sync") > 0 && l.files_at_rest())
            .await;
        if there {
            l.until("found", |l| l.no_line() && l.posted().1 > 0).await;
        } else {
            let line = l.failed_file();
            assert_eq!((line.reason, line.can_retry), (dropped, false));
            l.upload(upload::Message::Retry(line.id));
            l.settle(200).await;
        }
        assert_eq!(l.count("file"), 1);
    }
}

/// Cancelled during the look, nothing goes out; with the room closed meanwhile
/// the file still does. Seen red without the look.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_ends_with_a_cancel_and_outlives_its_room() {
    for cancels in [true, false] {
        let mut l = Live::new(&[]).await;
        let line = l.unconfirmed(Answer::Reset).await;
        l.chat.lock().unwrap().late_syncs = 1;
        let looks = l.count("sync");
        l.upload(upload::Message::Retry(line.id));
        wait_until("the look", || l.count("sync") > looks).await;
        let running = upload::transfers(l.e.sid.as_str(), "a", None);
        assert_eq!(running.len(), 1);
        if cancels {
            l.upload(upload::Message::Cancel(running[0].id));
        } else {
            l.open("b");
        }
        l.gate.add_permits(1);
        if cancels {
            l.settle(400).await;
            assert_eq!(l.count("file"), 1);
        } else {
            l.until("sent", |l| l.count("confirm") == 2 && l.no_line())
                .await;
        }
        assert!(l.no_line());
    }
}
