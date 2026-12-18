//! Holding a finished agent while its background work and subagents run.

use super::{AgentInbox, Event, Item, State};
use crate::agents::AgentHost;
use crate::Id;

impl AgentInbox {
    /// Subagents that started and did not go quiet.
    pub fn has_live_subagents(item: &Item, now: f64) -> bool {
        if item.subagents.is_empty() {
            return false;
        }
        match item.subagent_activity_at {
            Some(last) => now - last < Self::SUBAGENT_QUIET,
            None => true,
        }
    }

    /// Live subagents, or background shells not yet waited out.
    pub fn has_background_work(item: &Item, now: f64, host: &dyn AgentHost) -> bool {
        if Self::has_live_subagents(item, now) {
            return true;
        }
        let Some(pid) = item.pid else { return false };
        host.background_shells(pid).difference(&item.waited_out_shells).next().is_some()
    }

    /// Claude ended its turn while work it started in the background still
    /// runs: it stays listed as working until that ends. True when held.
    #[allow(clippy::too_many_arguments)]
    pub fn hold_for_background(
        &mut self,
        tab: Id,
        reply: Option<&str>,
        session_id: Option<&str>,
        cwd: Option<&str>,
        pid: Option<i32>,
        reported_at: Option<f64>,
        now: f64,
        host: &dyn AgentHost,
    ) -> bool {
        let Some(mut item) = self.items.get(&tab).cloned() else { return false };
        item.pid = pid.or(item.pid);
        // Subagents gone quiet were interrupted: they hold no later turn.
        if !Self::has_live_subagents(&item, now) {
            item.subagents.clear();
            if let Some(stored) = self.items.get_mut(&tab) {
                stored.subagents.clear();
            }
        }
        if !Self::has_background_work(&item, now, host) {
            return false;
        }
        item.held_since = item.held_since.or(Some(now));
        item.state = State::Working;
        item.background_ended_at = None;
        item.tool = Some(Self::BACKGROUND_TOOL.to_string());
        item.message = None;
        item.asks_question = false;
        item.fresh = false;
        item.reply = reply.map(str::to_string).or(item.reply);
        item.updated_at = now;
        item.session_id = session_id.map(str::to_string).or(item.session_id);
        item.cwd = cwd.map(str::to_string).or(item.cwd);
        item.reported_at = reported_at.or(item.reported_at);
        self.items.insert(tab, item);
        self.changed();
        true
    }

    /// Counts a subagent's start or stop.
    pub fn track_subagent(&mut self, id: Option<&str>, started: bool, tab: Id, now: f64) {
        let (Some(id), Some(item)) = (id, self.items.get_mut(&tab)) else { return };
        if started {
            if !item.stopped_subagents.contains(id) {
                item.subagents.insert(id.to_string());
            }
        } else {
            item.subagents.remove(id);
            item.stopped_subagents.insert(id.to_string());
        }
        item.subagent_activity_at = Some(now);
    }

    /// The background timer: ends holds whose work ended `BACKGROUND_GRACE`
    /// ago, or that lasted `BACKGROUND_LIMIT`.
    pub fn check_background(&mut self, now: f64, host: &mut dyn AgentHost) {
        let held: Vec<Item> = self.items.values().filter(|item| item.holds_for_background()).cloned().collect();
        for item in held {
            let tab = item.tab_id;
            if let Some(since) = item.held_since {
                if now - since >= Self::BACKGROUND_LIMIT {
                    // What still runs now is waited out: it holds no later turn.
                    let shells = item.pid.map(|pid| host.background_shells(pid)).unwrap_or_default();
                    if let Some(stored) = self.items.get_mut(&tab) {
                        stored.waited_out_shells.extend(shells);
                        stored.subagents.clear();
                    }
                    self.finish_hold(&item, now, host);
                    continue;
                }
            }
            if Self::has_background_work(&item, now, host) {
                if let Some(stored) = self.items.get_mut(&tab) {
                    stored.background_ended_at = None;
                }
                continue;
            }
            let Some(ended) = item.background_ended_at else {
                if let Some(stored) = self.items.get_mut(&tab) {
                    stored.background_ended_at = Some(now);
                }
                continue;
            };
            if now - ended >= Self::BACKGROUND_GRACE {
                self.finish_hold(&item, now, host);
            }
        }
    }

    fn finish_hold(&mut self, item: &Item, now: f64, host: &mut dyn AgentHost) {
        if let Some(stored) = self.items.get_mut(&item.tab_id) {
            stored.held_since = None;
        }
        let mut event = Event::new("stop").agent(&item.agent);
        event.reply = item.reply.clone();
        if self.apply(item.tab_id, event, now, host).is_some() {
            self.signal_attention(item.tab_id, host);
        }
    }
}
