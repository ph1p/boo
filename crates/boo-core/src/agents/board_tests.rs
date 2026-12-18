use super::*;

fn card(title: &str) -> NewCard {
    NewCard { title: title.into(), ..NewCard::default() }
}

fn after(title: &str, ids: &[u32]) -> NewCard {
    NewCard { title: title.into(), after: ids.to_vec(), ..NewCard::default() }
}

fn handle(_: Id) -> String {
    "t2".into()
}

fn command(boards: &mut Boards, lead: Id, caller: Id, json: Value) -> Value {
    let Value::Object(map) = json else { panic!("an object") };
    boards.handle_command(&map, lead, caller, "t1 lead", &handle)
}

#[test]
fn cards_wait_for_the_cards_before_them() {
    let lead = Id::new();
    let mut board = Board::new(lead);
    assert_eq!(board.add(card("spec")), Ok(1));
    assert_eq!(board.add(after("build", &[1])), Ok(2));
    assert_eq!(board.add(after("review", &[2, 1, 2])), Ok(3));
    assert_eq!(board.card(3).unwrap().after, vec![1, 2], "sorted, without repeats");

    let ready =
        |board: &Board| board.cards.iter().filter(|card| board.ready(card)).map(|card| card.id).collect::<Vec<_>>();
    assert_eq!(ready(&board), vec![1]);
    board.done(1, lead, None).unwrap();
    assert_eq!(ready(&board), vec![2]);
    board.done(2, lead, None).unwrap();
    assert_eq!(ready(&board), vec![3]);
    assert!(!board.complete());
    board.done(3, lead, None).unwrap();
    assert!(board.complete());
}

#[test]
fn adding_refuses_a_missing_card_or_title() {
    let mut board = Board::new(Id::new());
    assert_eq!(board.add(card("  ")), Err("a card needs a title".into()));
    assert_eq!(board.add(after("build", &[4])), Err("no card #4 to wait for".into()));
    assert_eq!(board.add(card(" spec ")), Ok(1), "a refused card takes no number");
    assert_eq!(board.card(1).unwrap().title, "spec");
}

#[test]
fn a_crew_board_takes_only_its_members_or_handles_as_owners() {
    let lead = Id::new();
    let mut boards = Boards::default();
    boards.open(lead, "app", vec!["backend".into(), "qa".into()], 2);
    let board = boards.boards.get_mut(&lead).unwrap();
    let owned = |owner: &str| NewCard { owner: Some(owner.into()), ..card("api") };
    assert_eq!(board.add(owned("designer")), Err("designer is not in crew app; the members are backend, qa".into()));
    assert_eq!(board.add(owned("backend")), Ok(1));
    assert_eq!(board.add(owned("t7")), Ok(2), "a handle names a running agent");
    assert_eq!(board.add(card("unowned")), Ok(3));

    let mut free = Board::new(lead);
    assert_eq!(free.add(owned("designer")), Ok(1), "a board without a crew takes any owner");
}

#[test]
fn a_member_sends_an_accept_card_to_review() {
    let (lead, member) = (Id::new(), Id::new());
    let mut board = Board::new(lead);
    board.add(NewCard { accept: true, ..card("design") }).unwrap();
    board.add(card("copy")).unwrap();
    assert_eq!(board.done(1, member, Some("see mock.png".into())), Ok(CardState::Review));
    assert_eq!(board.card(1).unwrap().member, Some(member), "the member that finished it");
    assert_eq!(board.card(1).unwrap().note.as_deref(), Some("see mock.png"));
    assert_eq!(board.done(2, member, None), Ok(CardState::Done), "no accept: done at once");
    assert_eq!(board.done(1, lead, None), Ok(CardState::Done), "the lead accepts it");
    assert_eq!(board.card(1).unwrap().note.as_deref(), Some("see mock.png"), "no note keeps the last");
}

#[test]
fn block_needs_a_reason_and_reopen_resets() {
    let lead = Id::new();
    let mut board = Board::new(lead);
    board.add(card("build")).unwrap();
    assert!(board.block(1, lead, " ".into()).is_err());
    board.block(1, lead, "no API key".into()).unwrap();
    assert_eq!(board.card(1).unwrap().state, CardState::Blocked);
    board.reopen(1, Some("key is in .env now".into())).unwrap();
    let reopened = board.card(1).unwrap();
    assert_eq!((reopened.state, reopened.note.as_deref()), (CardState::Todo, Some("key is in .env now")));
    assert!(board.done(9, lead, None).is_err());
}

#[test]
fn a_closed_member_frees_its_card_and_a_closed_lead_drops_the_board() {
    let (lead, member) = (Id::new(), Id::new());
    let mut boards = Boards::default();
    command(&mut boards, lead, lead, json!({"op": "add", "title": "build", "owner": "developer"}));
    let board = boards.boards.get_mut(&lead).unwrap();
    board.cards[0].member = Some(member);
    board.cards[0].state = CardState::Doing;
    let before = boards.revision();
    boards.tab_closed(member);
    let card = &boards.get(lead).unwrap().cards[0];
    assert_eq!((card.state, card.member), (CardState::Todo, None));
    assert!(boards.revision() > before);
    boards.tab_closed(lead);
    assert!(boards.is_empty());
}

#[test]
fn commands_add_list_show_and_change_cards() {
    let (lead, member) = (Id::new(), Id::new());
    let mut boards = Boards::default();
    let added = command(
        &mut boards,
        lead,
        lead,
        json!({"op": "add", "title": "spec", "owner": "po", "criteria": "one page", "accept": true}),
    );
    assert_eq!(added["id"], 1);
    assert_eq!(added["card"]["owner"], "po");
    let added = command(&mut boards, lead, lead, json!({"op": "add", "title": "build", "after": "#1"}));
    assert_eq!(added["card"]["after"], json!([1]));
    assert_eq!(added["card"]["ready"], false);
    let refused = command(&mut boards, lead, lead, json!({"op": "add", "title": "x", "after": "1,zwei"}));
    assert_eq!(refused["ok"], false);

    let done = command(&mut boards, lead, member, json!({"op": "done", "id": "#1", "note": "wrote SPEC.md"}));
    assert_eq!(done["state"], "review");
    let shown = command(&mut boards, lead, member, json!({"op": "show", "id": 1}));
    assert_eq!(shown["card"]["member_handle"], "t2");
    assert_eq!(shown["card"]["note"], "wrote SPEC.md");

    let list = command(&mut boards, lead, lead, json!({"op": "list"}));
    assert_eq!(list["board"]["lead_label"], "t1 lead");
    assert_eq!(list["board"]["cards"].as_array().map(Vec::len), Some(2));
    assert_eq!(list["board"]["max_members"], 4);

    let limit = command(&mut boards, lead, lead, json!({"op": "limit", "max_members": 2}));
    assert_eq!(limit["max_members"], 2);
    assert_eq!(command(&mut boards, lead, lead, json!({"op": "limit", "max_members": 0}))["ok"], false);
    assert_eq!(command(&mut boards, lead, lead, json!({"op": "show", "id": 7}))["ok"], false);
    assert_eq!(command(&mut boards, lead, lead, json!({"op": "nope"}))["ok"], false);

    assert_eq!(command(&mut boards, lead, lead, json!({"op": "clear"}))["removed"], 2);
    assert!(boards.is_empty());
}

#[test]
fn listing_an_empty_board_creates_none() {
    let lead = Id::new();
    let mut boards = Boards::default();
    let list = command(&mut boards, lead, lead, json!({"op": "list"}));
    assert_eq!(list["board"]["cards"], json!([]));
    assert!(boards.is_empty());
    assert_eq!(boards.to_session(), None);
}

#[test]
fn boards_come_back_on_the_new_tab_ids() {
    let (lead, member, gone) = (Id::new(), Id::new(), Id::new());
    let mut boards = Boards::default();
    for title in ["spec", "build"] {
        command(&mut boards, lead, lead, json!({"op": "add", "title": title}));
    }
    command(&mut boards, lead, lead, json!({"op": "limit", "max_members": 3}));
    {
        let board = boards.boards.get_mut(&lead).unwrap();
        board.cards[0].member = Some(member);
        board.cards[0].state = CardState::Doing;
        board.cards[1].member = Some(gone);
        board.cards[1].state = CardState::Doing;
    }
    let saved = boards.to_session().unwrap();

    let (new_lead, new_member) = (Id::new(), Id::new());
    let map = |id: Id| match id {
        id if id == lead => Some(new_lead),
        id if id == member => Some(new_member),
        _ => None,
    };
    let mut restored = Boards::default();
    restored.restore(&saved, &map);
    let board = restored.get(new_lead).expect("the board on the lead's new id");
    assert_eq!((board.max_members, board.issued), (3, 2));
    assert_eq!((board.cards[0].state, board.cards[0].member), (CardState::Doing, Some(new_member)));
    assert_eq!((board.cards[1].state, board.cards[1].member), (CardState::Todo, None), "its member is gone");

    let mut orphaned = Boards::default();
    orphaned.restore(&saved, &|_| None);
    assert!(orphaned.is_empty(), "the lead did not come back");
    orphaned.restore(&json!("not boards"), &map);
    assert!(orphaned.is_empty());
}

#[test]
fn card_numbers_read_several_spellings() {
    assert_eq!(card_number(&json!(3)), Some(3));
    assert_eq!(card_number(&json!("#3")), Some(3));
    assert_eq!(card_number(&json!(" 3 ")), Some(3));
    assert_eq!(card_number(&json!("three")), None);
    assert_eq!(card_numbers(&json!("1, #2 3")), Ok(vec![1, 2, 3]));
    assert_eq!(card_numbers(&json!([1, "#2"])), Ok(vec![1, 2]));
}

#[test]
fn a_card_line_is_the_last_line_of_a_reply() {
    let line = |text: &str| CardLine::parse(text).map(|line| (line.kind, line.id, line.text));
    assert_eq!(line("Done.\n\nDONE #3\n"), Some((LineKind::Done, 3, String::new())));
    assert_eq!(line("BLOCKED #2: no key"), Some((LineKind::Blocked, 2, "no key".into())));
    assert_eq!(line("`QUESTION #12 which port?`"), Some((LineKind::Question, 12, "which port?".into())));
    assert_eq!(line("DONE #3\nthen more"), None, "not the last line");
    assert_eq!(line("DONE #3x"), None);
    assert_eq!(line("done #3"), None);
    assert_eq!(line(""), None);
}

#[test]
fn take_holds_a_card_for_its_member() {
    let (lead, member, other) = (Id::new(), Id::new(), Id::new());
    let mut board = Board::new(lead);
    board.add(card("api")).unwrap();
    assert_eq!(board.take(1, member), Ok(()));
    assert_eq!((board.card(1).unwrap().state, board.card(1).unwrap().member), (CardState::Doing, Some(member)));
    assert_eq!(board.take(1, other), Err("card #1 is taken".into()));
    assert_eq!(board.take(1, member), Ok(()), "taking it again is fine");
    board.done(1, lead, None).unwrap();
    assert_eq!(board.take(1, other), Err("card #1 is done".into()));
    assert_eq!(board.take(2, other), Err("no card #2".into()));
}

#[test]
fn a_reopened_card_briefs_its_member_with_the_note() {
    let mut board = Board::new(Id::new());
    let id = board.add(card("api")).unwrap();
    assert!(!board.brief(id).unwrap().contains("Note on this card"));
    board.reopen(id, Some("use cursors, not offsets".into())).unwrap();
    assert!(board.brief(id).unwrap().contains("\nNote on this card: use cursors, not offsets\n"));
}
