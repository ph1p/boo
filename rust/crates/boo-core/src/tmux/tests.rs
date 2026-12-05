use super::*;

fn line(text: &str) -> Line {
    parse(text.as_bytes())
}

fn s(text: &str) -> String {
    text.to_string()
}

#[test]
fn parses_notifications() {
    assert_eq!(line("%begin 1730000000 12 0"), Line::Begin { number: s("12"), from_client: false });
    assert_eq!(line("%begin 1730000000 13 1"), Line::Begin { number: s("13"), from_client: true });
    assert_eq!(line("%end 1730000000 13 1"), Line::End { number: s("13") });
    assert_eq!(line("%error 1730000000 13 1"), Line::Error { number: s("13") });
    assert_eq!(line("%window-add @3"), Line::WindowAdd { window: s("@3") });
    assert_eq!(line("%unlinked-window-close @3"), Line::WindowClose { window: s("@3") });
    assert_eq!(line("%window-renamed @3 my shell"), Line::WindowRenamed { window: s("@3"), name: s("my shell") });
    assert_eq!(line("%session-changed $0 0"), Line::SessionChanged { id: s("$0"), name: s("0") });
    assert_eq!(line("%session-renamed $0 my work"), Line::SessionRenamed { id: s("$0"), name: s("my work") });
    assert_eq!(
        line("%layout-change @0 8205,80x24,0,0,0 8205,80x24,0,0,0 *"),
        Line::LayoutChange { window: s("@0"), layout: s("8205,80x24,0,0,0"), zoomed: false }
    );
    assert_eq!(
        line("%layout-change @0 8205,80x24,0,0,0 b25d,80x24,0,0,1 *Z"),
        Line::LayoutChange { window: s("@0"), layout: s("8205,80x24,0,0,0"), zoomed: true }
    );
    assert_eq!(line("%window-pane-changed @1 %4"), Line::WindowPaneChanged { window: s("@1"), pane: s("%4") });
    assert_eq!(line("%session-window-changed $0 @2"), Line::SessionWindowChanged { session: s("$0"), window: s("@2") });
    assert_eq!(line("%pause %3"), Line::Pause { pane: s("%3") });
    assert_eq!(line("%continue %3"), Line::Resume { pane: s("%3") });
    assert_eq!(line("%paste-buffer-changed buffer0"), Line::PasteBufferChanged { name: s("buffer0") });
    assert_eq!(
        line("%subscription-changed boo-cwd $0 @1 0 %2 : /Users/me/my dir"),
        Line::SubscriptionChanged { name: s("boo-cwd"), pane: s("%2"), value: s("/Users/me/my dir") }
    );
    assert_eq!(
        line("%subscription-changed s $0 - - - : x"),
        Line::SubscriptionChanged { name: s("s"), pane: s(""), value: s("x") }
    );
    assert_eq!(line("%exit"), Line::Exit);
    assert_eq!(line("%sessions-changed"), Line::SessionsChanged);
    assert_eq!(line("@0 1 layout name"), Line::Other);
}

#[test]
fn output_is_unescaped() {
    assert_eq!(
        line(r"%output %1 a\033[1mb\015\012\134"),
        Line::Output { pane: s("%1"), data: b"a\x1b[1mb\r\n\\".to_vec() }
    );
    assert_eq!(line("%output %2 grüß"), Line::Output { pane: s("%2"), data: "grüß".as_bytes().to_vec() });
    assert_eq!(line(r"%extended-output %4 120 : x\033"), Line::Output { pane: s("%4"), data: vec![0x78, 0x1B] });
    assert_eq!(unescape(br"a\9b\01"), br"a\9b\01".to_vec());
    assert_eq!(unescape(br"\033[31mred\\x\\033"), b"\x1b[31mred\\x\\033".to_vec());
}

#[test]
fn name_sequence_is_dropped() {
    let mut filter = NameSequenceFilter::default();
    assert_eq!(filter.filter(b"a\x1bkvim\x1b\\b\x1b[1mc"), b"ab\x1b[1mc".to_vec());
    assert_eq!(filter.filter(b"x\x1b"), b"x".to_vec());
    assert_eq!(filter.filter(b"kna"), Vec::<u8>::new());
    assert_eq!(filter.filter(b"me\x1b"), Vec::<u8>::new());
    assert_eq!(filter.filter(b"\\y\x1b"), b"y".to_vec());
    assert_eq!(filter.filter(b"]0;t\x07"), b"\x1b]0;t\x07".to_vec());
}

#[test]
fn parses_layouts() {
    assert_eq!(
        parse_layout("8205,80x24,0,0{40x24,0,0,0,39x24,41,0,1}"),
        Some(Layout::Split {
            side_by_side: true,
            size: CellSize::new(80, 24),
            children: vec![
                Layout::Pane { id: s("%0"), size: CellSize::new(40, 24) },
                Layout::Pane { id: s("%1"), size: CellSize::new(39, 24) },
            ],
        })
    );
    let nested = parse_layout("ab12,80x24,0,0[80x12,0,0,0,80x11,0,13{40x11,0,13,1,39x11,41,13,2}]").unwrap();
    assert_eq!(nested.pane_ids(), vec![s("%0"), s("%1"), s("%2")]);
    assert_eq!(nested.pane_sizes().get("%2"), Some(&CellSize::new(39, 11)));
    assert_eq!(parse_layout("b25d,80x24,0,0,7"), Some(Layout::Pane { id: s("%7"), size: CellSize::new(80, 24) }));
    assert_eq!(parse_layout("b25d,80x24,0,0{40x24,0,0,0"), None);
    assert_eq!(parse_layout("garbage"), None);
}

#[test]
fn split_tree_nests_and_keeps_ratios() {
    let layout = parse_layout("0000,80x24,0,0{26x24,0,0,0,26x24,27,0,1,26x24,54,0,2}").unwrap();
    let ids: HashMap<String, Id> = ["%0", "%1", "%2"].iter().map(|id| (s(id), Id::new())).collect();
    let tree = split_tree(&layout, &mut |id| ids[id]);
    let SplitTree::Split { direction, first, second, ratio: outer } = tree else { panic!("not a split") };
    assert_eq!(direction, SplitDirection::Horizontal);
    assert_eq!(*first, SplitTree::Leaf(ids["%0"]));
    let SplitTree::Split { first: b, second: c, ratio: inner, .. } = *second else { panic!("not nested") };
    assert_eq!((*b, *c), (SplitTree::Leaf(ids["%1"]), SplitTree::Leaf(ids["%2"])));
    assert!((outer - 26.0 / 79.0).abs() < 0.001);
    assert!((inner - 0.5).abs() < 0.001);
}

#[test]
fn client_size_counts_dividers() {
    let (a, b, c) = (Id::new(), Id::new(), Id::new());
    let tree = SplitTree::Split {
        direction: SplitDirection::Horizontal,
        first: Box::new(SplitTree::Leaf(a)),
        second: Box::new(SplitTree::Split {
            direction: SplitDirection::Vertical,
            first: Box::new(SplitTree::Leaf(b)),
            second: Box::new(SplitTree::Leaf(c)),
            ratio: 0.5,
        }),
        ratio: 0.5,
    };
    let sizes = HashMap::from([(a, CellSize::new(40, 24)), (b, CellSize::new(39, 12)), (c, CellSize::new(39, 11))]);
    assert_eq!(client_size(&tree, &sizes), Some(CellSize::new(80, 24)));
    assert_eq!(client_size(&tree, &HashMap::from([(a, CellSize::new(40, 24))])), None);
}

#[test]
fn window_info_reads_the_format() {
    assert_eq!(
        window_info("@2 1 8205,80x24,0,0,0 %0 1 vim notes.md"),
        Some(WindowInfo {
            id: s("@2"),
            active: true,
            layout: s("8205,80x24,0,0,0"),
            active_pane: s("%0"),
            zoomed: true,
            name: s("vim notes.md"),
        })
    );
    assert_eq!(window_info("@2 0 8205,80x24,0,0,0 %0 0").map(|info| info.name), Some(s("")));
    assert_eq!(window_info("@2 0 8205,80x24,0,0,0 vim"), None);
    assert_eq!(window_info("%begin 1 2 1"), None);
}

#[test]
fn versions_compare() {
    assert_eq!(version("3.6b"), 3.6);
    assert_eq!(version("3.2a"), 3.2);
    assert_eq!(version("next-3.4"), 3.4);
    assert_eq!(version("master"), f64::INFINITY);
    assert_eq!(version("openbsd-7.4"), f64::INFINITY);
    assert!(version("3.2") >= CONTROL_FEATURES_VERSION);
    assert!(version("3.1c") < CONTROL_FEATURES_VERSION);
}

#[test]
fn move_window_follows_boo_order() {
    let order = |ids: &[&str]| ids.iter().map(|id| s(id)).collect::<Vec<_>>();
    assert_eq!(move_window("@3", &order(&["@1", "@3", "@2"])).as_deref(), Some("move-window -a -s @3 -t @1"));
    assert_eq!(move_window("@3", &order(&["@3", "@1", "@2"])).as_deref(), Some("move-window -b -s @3 -t @1"));
    assert_eq!(move_window("@3", &order(&["@3"])), None);
    assert_eq!(move_window("@9", &order(&["@1", "@3"])), None);
}

#[test]
fn windows_to_open_keep_the_active_one() {
    let windows: Vec<WindowInfo> = (0..4)
        .map(|n| WindowInfo {
            id: format!("@{n}"),
            active: n == 2,
            layout: s(""),
            active_pane: format!("%{n}"),
            zoomed: false,
            name: format!("w{n}"),
        })
        .collect();
    let ids = |list: Vec<WindowInfo>| list.into_iter().map(|window| window.id).collect::<Vec<_>>();
    assert_eq!(ids(windows_to_open(&windows, None)), ["@0", "@1", "@2", "@3"]);
    assert_eq!(ids(windows_to_open(&windows, Some(&HashSet::from([s("@0")])))), ["@0", "@2"]);
    assert_eq!(ids(windows_to_open(&windows, Some(&HashSet::new()))), ["@2"]);
}

#[test]
fn send_keys_hex_and_chunks() {
    assert_eq!(send_keys("%1", b"a;\n"), vec![s("send-keys -t %1 -H 61 3b 0a")]);
    let commands = send_keys("%1", &vec![0x41; SEND_KEYS_CHUNK + 1]);
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[1], "send-keys -t %1 -H 41");
    assert!(send_keys("%1", b"").is_empty());
}

#[test]
fn redraw_puts_the_cursor_back() {
    let out = redraw(&[b"one".to_vec(), b"two".to_vec()], Some("3 1"));
    assert_eq!(out, b"\x1b[H\x1b[2Jone\r\ntwo\x1b[0m\x1b[2;4H".to_vec());
    assert_eq!(redraw(&[], None), b"\x1b[H\x1b[2J\x1b[0m".to_vec());
}

#[test]
fn bridge_framing_round_trips() {
    let input = encode(&BridgeFrame::Input(vec![1, 2, 3]));
    let resize = encode(&BridgeFrame::Resize(CellSize::new(300, 50)));
    let both = [input.clone(), resize.clone()].concat();
    assert_eq!(decode(&both), Decoded::Frame { frame: BridgeFrame::Input(vec![1, 2, 3]), consumed: input.len() });
    assert_eq!(
        decode(&both[input.len()..]),
        Decoded::Frame { frame: BridgeFrame::Resize(CellSize::new(300, 50)), consumed: resize.len() }
    );
    assert_eq!(decode(&input[..input.len() - 1]), Decoded::Incomplete);
    assert_eq!(decode(&[b'i', 0, 0]), Decoded::Incomplete);
    assert_eq!(decode(&[b'x', 0, 0, 0, 0]), Decoded::Malformed);
    assert_eq!(decode(&[b'r', 0, 0, 0, 1, 9]), Decoded::Malformed);
    assert_eq!(decode(&[b'i', 0, 0x10, 0, 1]), Decoded::Malformed);
}

#[test]
fn parses_session_list() {
    let output = "main\t3\t1\nmy work\t1\t0\nbroken line\n\tx\t0\n";
    assert_eq!(
        parse_sessions(output),
        vec![
            Session { name: s("main"), windows: 3, attached: true },
            Session { name: s("my work"), windows: 1, attached: false },
        ]
    );
    assert!(parse_sessions("").is_empty());
}

#[test]
fn session_summary() {
    assert_eq!(Session { name: s("a"), windows: 1, attached: false }.summary(), "1 window");
    assert_eq!(Session { name: s("a"), windows: 2, attached: true }.summary(), "2 windows, attached elsewhere");
}

#[test]
fn attach_commands_quote() {
    assert_eq!(attach_command(None, None), "command tmux -CC new-session");
    assert_eq!(attach_command(Some("it's"), None), "command tmux -CC new-session -A -s 'it'\\''s'");
    assert_eq!(attach_command(Some("main"), Some("web")), "ssh -t 'web' 'tmux -CC new-session -A -s '\\''main'\\'''");
}

#[test]
fn remembered_hosts_go_first() {
    let hosts: Vec<String> = (0..8).map(|n| format!("h{n}")).collect();
    let list = remember_host(&hosts, "h3");
    assert_eq!(list[0], "h3");
    assert_eq!(list.len(), 8);
    assert_eq!(list.iter().filter(|host| *host == "h3").count(), 1);
    assert_eq!(remember_host(&hosts, "new").last().map(String::as_str), Some("h6"));
}
