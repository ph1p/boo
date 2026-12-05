//! Broadcast Input: the panes of one workspace that receive each other's
//! typing (Swift's `BroadcastGroup`, "All Panes" mode).

use crate::content::ContentType;
use crate::workspace::Workspace;
use crate::Id;

/// A broadcast over every eligible pane of one workspace, including panes
/// split off later.
#[derive(Clone, Debug, PartialEq)]
pub struct Broadcast {
    pub workspace: Id,
    /// Set once the group had two members; dropping to one then ends it.
    had_peers: bool,
}

impl Broadcast {
    pub fn new(workspace: Id) -> Self {
        Self { workspace, had_peers: false }
    }

    /// Only a pane showing a plain terminal takes part: never an agent's
    /// tab, whose prompt would take every keystroke as an instruction.
    /// `is_agent` says which tabs run an agent.
    pub fn is_eligible(ws: &Workspace, pane: Id, is_agent: impl Fn(Id) -> bool) -> bool {
        ws.pane(pane).and_then(|p| p.active_tab()).is_some_and(|tab| {
            tab.content_type() == ContentType::Terminal && tab.state.agent_session_id.is_none() && !is_agent(tab.id)
        })
    }

    /// The member panes in leaf order with their front tab.
    pub fn members(ws: &Workspace, is_agent: impl Fn(Id) -> bool) -> Vec<(Id, Id)> {
        ws.split_tree()
            .leaf_ids()
            .into_iter()
            .filter(|pane| Self::is_eligible(ws, *pane, &is_agent))
            .filter_map(|pane| Some((pane, ws.pane(pane)?.active_tab_id()?)))
            .collect()
    }

    /// Records the member count; true when the group shrank to one and the
    /// broadcast should end.
    pub fn shrank_to_one(&mut self, members: usize) -> bool {
        if members >= 2 {
            self.had_peers = true;
        }
        self.had_peers && members < 2
    }

    /// The tabs typing into `source` goes to as well: every other member's
    /// front tab. Empty when `source` is no member, so typing elsewhere
    /// stays private.
    pub fn targets(members: &[(Id, Id)], source: Id) -> Vec<Id> {
        if !members.iter().any(|(_, tab)| *tab == source) {
            return Vec::new();
        }
        members.iter().map(|(_, tab)| *tab).filter(|tab| *tab != source).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::SidebarWorkspaceState;
    use crate::SplitDirection;

    fn front(ws: &Workspace, pane: Id) -> Id {
        ws.pane(pane).unwrap().active_tab_id().unwrap()
    }

    #[test]
    fn members_are_the_plain_terminals_in_leaf_order() {
        let mut ws = Workspace::new("/w", SidebarWorkspaceState::default());
        let a = ws.active_pane_id();
        let b = ws.split_pane(a, SplitDirection::Horizontal, Some("/w"), false).unwrap();
        let c = ws.split_pane(b, SplitDirection::Vertical, Some("/w"), false).unwrap();
        ws.pane_mut(c).unwrap().add_tab_of(ContentType::Browser, "/w", None);
        let members = Broadcast::members(&ws, |_| false);
        assert_eq!(members.iter().map(|m| m.0).collect::<Vec<_>>(), vec![a, b]);
        let agent = front(&ws, b);
        assert_eq!(Broadcast::members(&ws, |tab| tab == agent).len(), 1);
        ws.pane_mut(a).unwrap().tab_mut(0).unwrap().state.agent_session_id = Some("s".into());
        assert_eq!(Broadcast::members(&ws, |_| false).len(), 1);
    }

    #[test]
    fn typing_fans_out_only_from_a_member() {
        let members = [(Id::new(), Id::new()), (Id::new(), Id::new()), (Id::new(), Id::new())];
        let source = members[1].1;
        assert_eq!(Broadcast::targets(&members, source), vec![members[0].1, members[2].1]);
        assert!(Broadcast::targets(&members, Id::new()).is_empty());
    }

    #[test]
    fn it_ends_when_it_shrinks_to_one_member() {
        let mut b = Broadcast::new(Id::new());
        assert!(!b.shrank_to_one(1), "a single pane may still split");
        assert!(!b.shrank_to_one(3));
        assert!(!b.shrank_to_one(2));
        assert!(b.shrank_to_one(1));
    }
}
