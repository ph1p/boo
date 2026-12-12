use super::reordered;

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_tab_tucked_back_lands_once_where_it_was_dropped() {
    let order = ids(&["a", "b", "c"]);
    assert_eq!(reordered(&order, "x", 1), ids(&["a", "x", "b", "c"]));
    assert_eq!(reordered(&order, "a", 3), ids(&["b", "c", "a"]), "moved, not doubled");
    assert_eq!(reordered(&order, "c", 0), ids(&["c", "a", "b"]));
    assert_eq!(reordered(&order, "x", 9), ids(&["a", "b", "c", "x"]));
}
