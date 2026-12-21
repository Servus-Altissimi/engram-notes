use std::fs;

use engram::{
    note::Kind,
    store::{Change, Draft, Outcome, Space, Store, today},
};
use tempfile::TempDir;

fn open() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path(), "personal").unwrap();
    (dir, store)
}

fn draft(name: &str, text: &str) -> Draft {
    Draft {
        name: name.into(),
        about: format!("About {name}"),
        topics: vec!["Thing".into()],
        text: text.into(),
        ..Draft::default()
    }
}

fn names(store: &Store) -> Vec<String> {
    store.notes().unwrap().into_iter().map(|e| e.note.name).collect()
}

#[test]
fn saves_only_when_asked() {
    let (_dir, store) = open();
    assert_eq!(store.remember(draft("A Note", "x"), true).unwrap(), Outcome::Saved("a-note".into()));
    assert_eq!(
        store.remember(Draft { why: "w".into(), ..draft("b", "y") }, false).unwrap(),
        Outcome::Waiting("b".into())
    );
    assert_eq!(names(&store), ["a-note"]);
    let inbox = store.inbox().unwrap();
    assert_eq!((inbox[0].change, inbox[0].why.as_str(), inbox[0].note.text.as_str()), (Change::New, "w", "y"));
    assert_eq!(store.keep("b").unwrap(), "b");
    assert_eq!(names(&store), ["a-note", "b"]);
    assert!(store.inbox().unwrap().is_empty() && store.keep("b").is_err());
}

#[test]
fn replaces_after_approval() {
    let (_dir, store) = open();
    store.remember(draft("server", "old"), true).unwrap();
    assert!(store.remember(draft("server", "new"), true).unwrap_err().to_string().contains("pass replaces"));
    let change = || Draft { replaces: Some("server".into()), ..draft("server", "new") };
    store.remember(change(), false).unwrap();
    assert_eq!(store.get("server").unwrap().note.text, "old");
    store.keep("server").unwrap();
    assert_eq!(store.get("server").unwrap().note.text, "new");

    // Another session changed the note while the proposal waited.
    store.remember(change(), false).unwrap();
    store.remember(Draft { text: "newest".into(), ..change() }, true).unwrap();
    assert!(store.keep("server").unwrap_err().to_string().contains("changed after"));
    assert_eq!(store.get("server").unwrap().note.text, "newest");
    assert_eq!(store.drop_proposal("server").unwrap().note.text, "new");
}

#[test]
fn renames_into_archive() {
    let (_dir, store) = open();
    store.remember(draft("server", "old"), true).unwrap();
    store.remember(Draft { replaces: Some("server".into()), ..draft("server-login", "new") }, false).unwrap();
    store.keep("server-login").unwrap();
    assert_eq!(names(&store), ["server-login"]);
    assert_eq!(store.archived().unwrap()[0].note.text, "old");
}

#[test]
fn numbers_equal_proposals() {
    let (_dir, store) = open();
    store.remember(draft("a", "1"), false).unwrap();
    assert_eq!(store.remember(draft("a", "2"), false).unwrap(), Outcome::Waiting("a-2".into()));
    assert_eq!(store.keep("a-2").unwrap(), "a");
    assert_eq!(store.get("a").unwrap().note.text, "2");
    assert!(store.keep("a").unwrap_err().to_string().contains("exists by now"));
}

#[test]
fn forgets_and_restores() {
    let (_dir, store) = open();
    store.remember(draft("a", "x"), true).unwrap();
    assert_eq!(store.forget("a", "old", false).unwrap(), Outcome::Waiting("a".into()));
    assert_eq!(names(&store), ["a"]);
    store.keep("a").unwrap();
    assert!(names(&store).is_empty());
    store.restore("a").unwrap();
    assert_eq!(store.get("a").unwrap().note.text, "x");
    assert!(store.archived().unwrap().is_empty() && store.restore("a").is_err());
    // A second round must not overwrite what the archive holds.
    store.forget("a", "", true).unwrap();
    store.remember(draft("a", "y"), true).unwrap();
    store.forget("a", "", true).unwrap();
    assert_eq!(store.archived().unwrap().len(), 2);
}

#[test]
fn separates_profiles() {
    let (dir, personal) = open();
    let work = Store::open(dir.path(), "work").unwrap();
    personal.remember(draft("private", "x"), true).unwrap();
    work.remember(draft("job", "x"), true).unwrap();
    personal.remember(Draft { space: Space::Shared, ..draft("style", "x") }, true).unwrap();
    work.remember(draft("idea", "x"), false).unwrap();
    assert_eq!(names(&personal), ["private", "style"]);
    assert_eq!(names(&work), ["job", "style"]);
    assert!(work.get("private").is_err() && work.get("../personal/private").is_err());
    assert!(personal.inbox().unwrap().is_empty());
    for bad in ["shared", "", "../x", "A"] {
        assert!(Store::open(dir.path(), bad).is_err(), "{bad}");
    }
}

#[test]
fn refuses_bad_drafts() {
    let (_dir, store) = open();
    let bad = [
        Draft { name: "...".into(), ..draft("a", "x") },
        Draft { about: " ".into(), ..draft("a", "x") },
        Draft { about: "a".repeat(201), ..draft("a", "x") },
        Draft { topics: vec![], ..draft("a", "x") },
        draft("a", " \n"),
        draft("a", &"x".repeat(8_001)),
        draft("a", "password: `hunter22`"),
        Draft { replaces: Some("none".into()), ..draft("a", "x") },
        Draft { why: "token ghp_this-is-not-a-real-token".into(), ..draft("a", "x") },
    ];
    for draft in bad {
        let about = format!("{draft:.60?}");
        assert!(store.remember(draft, false).is_err(), "{about}");
    }
    assert!(names(&store).is_empty() && store.inbox().unwrap().is_empty());
}

#[test]
fn finds_unused() {
    let (dir, store) = open();
    store.remember(Draft { kind: Kind::Rule, ..draft("fresh", "x") }, true).unwrap();
    let old = "---\nabout: a\ntopics: t\nkind: fact\ncreated: 2025-01-01\nchecked: 2025-01-01\n---\n\nx\n";
    for name in ["old", "used"] {
        fs::write(dir.path().join(format!("personal/{name}.md")), old).unwrap();
    }
    fs::write(dir.path().join("personal/bare.md"), "typed by hand").unwrap();
    store.used(&[&store.get("used").unwrap()]).unwrap();
    assert_eq!(store.usage(&store.get("used").unwrap()).unwrap().last, today());
    let stale: Vec<_> = store.stale().unwrap().into_iter().map(|(e, last)| (e.note.name, last)).collect();
    assert_eq!(stale, [("bare".into(), String::new()), ("old".into(), "2025-01-01".to_string())]);
}

#[test]
fn follows_a_rename() {
    let (_dir, store) = open();
    store.remember(draft("a", "x"), true).unwrap();
    assert_eq!(store.retopic("thing", "New Name").unwrap(), ["a"]);
    assert_eq!(store.get("a").unwrap().note.topics, ["thing", "new-name"]);
    assert!(store.retopic("thing", "new-name").unwrap().is_empty() && store.retopic("thing", "!").is_err());
}

#[test]
fn survives_parallel_writers() {
    let (dir, store) = open();
    std::thread::scope(|scope| {
        for n in 0..8 {
            let root = dir.path();
            scope.spawn(move || {
                let store = Store::open(root, "personal").unwrap();
                store.remember(draft(&format!("n{n}"), "x"), true).unwrap();
                store.remember(draft("same", "x"), false).unwrap();
                store.used(&[&store.get(&format!("n{n}")).unwrap()]).unwrap();
            });
        }
    });
    assert_eq!((names(&store).len(), store.inbox().unwrap().len()), (8, 8));
    assert!(store.notes().unwrap().iter().all(|e| store.usage(e).unwrap().count == 1));
}
