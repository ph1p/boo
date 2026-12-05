//! Estimated agent spend against a budget per task and per day: amber at
//! 80 %, red plus one notice when a budget is passed. Warn only.

use crate::Id;
use std::collections::BTreeMap;

/// How close an estimated cost is to its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum BudgetLevel {
    #[default]
    Ok,
    /// 80 % or more.
    Warning,
    /// At or past the budget.
    Over,
}

impl BudgetLevel {
    pub fn of(cost: f64, budget: Option<f64>) -> BudgetLevel {
        let Some(budget) = budget.filter(|budget| *budget > 0.0) else { return BudgetLevel::Ok };
        if cost >= budget {
            BudgetLevel::Over
        } else if cost >= budget * 0.8 {
            BudgetLevel::Warning
        } else {
            BudgetLevel::Ok
        }
    }
}

/// Last level per budget key, so each crossing notifies once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BudgetCrossings {
    levels: BTreeMap<String, BudgetLevel>,
}

impl BudgetCrossings {
    /// Records `key`'s new level; true when it just went over.
    pub fn update(&mut self, key: &str, cost: f64, budget: Option<f64>) -> bool {
        let level = BudgetLevel::of(cost, budget);
        let previous = self.levels.insert(key.to_string(), level).unwrap_or_default();
        level == BudgetLevel::Over && previous < BudgetLevel::Over
    }

    pub fn reset(&mut self) {
        self.levels.clear();
    }

    pub fn levels(&self) -> &BTreeMap<String, BudgetLevel> {
        &self.levels
    }
}

/// A budget passed: what the app shows as a notification. `tab` is the
/// agent's tab for a task budget.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetNotice {
    pub title: String,
    pub body: String,
    pub tab: Option<Id>,
}

/// Estimated cost per task (the session of each agent in the inbox) and
/// for today (every Claude Code session, `AgentCostSummary`).
#[derive(Debug, Clone, Default)]
pub struct AgentBudget {
    /// Estimated cost of each agent's session, by tab.
    pub task_costs: BTreeMap<Id, f64>,
    /// Today's estimated cost of every Claude Code session.
    pub today_total: f64,
    /// Start of the day the totals are for (Unix seconds).
    pub day: f64,
    crossings: BudgetCrossings,
}

impl AgentBudget {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn day_level(&self, per_day: Option<f64>) -> BudgetLevel {
        BudgetLevel::of(self.today_total, per_day)
    }

    pub fn task_level(&self, tab: Id, per_task: Option<f64>) -> BudgetLevel {
        BudgetLevel::of(self.task_costs.get(&tab).copied().unwrap_or(0.0), per_task)
    }

    /// The worst of the day and every task.
    pub fn level(&self, per_task: Option<f64>, per_day: Option<f64>) -> BudgetLevel {
        self.task_costs
            .keys()
            .map(|tab| self.task_level(*tab, per_task))
            .fold(self.day_level(per_day), BudgetLevel::max)
    }

    /// New task costs (tab, session id, total); a notice for each task that
    /// just passed `per_task`. `label` names an agent by its tab.
    pub fn apply_tasks(
        &mut self,
        costs: &[(Id, String, f64)],
        day_start: f64,
        per_task: Option<f64>,
        label: impl Fn(Id) -> String,
    ) -> Vec<BudgetNotice> {
        if day_start != self.day {
            self.day = day_start;
            self.today_total = 0.0;
            self.crossings.reset();
        }
        self.task_costs.clear();
        let mut notices = Vec::new();
        for (tab, session, total) in costs {
            self.task_costs.insert(*tab, *total);
            if self.crossings.update(&format!("task:{session}"), *total, per_task) {
                if let Some(budget) = per_task {
                    notices.push(BudgetNotice {
                        title: format!("{} passed its budget", label(*tab)),
                        body: format!("≈ {} of {}", Self::format(*total), Self::format(budget)),
                        tab: Some(*tab),
                    });
                }
            }
        }
        notices
    }

    /// Today's new total; a notice when it just passed `per_day`.
    pub fn apply_day(&mut self, total: f64, per_day: Option<f64>) -> Option<BudgetNotice> {
        self.today_total = total;
        if !self.crossings.update("day", total, per_day) {
            return None;
        }
        let budget = per_day?;
        Some(BudgetNotice {
            title: "Daily agent budget passed".to_string(),
            body: format!("Today ≈ {} of {}", Self::format(total), Self::format(budget)),
            tab: None,
        })
    }

    /// Tracking was turned off: forget every cost. True when anything changed.
    pub fn stop(&mut self) -> bool {
        if self.task_costs.is_empty() && self.today_total <= 0.0 {
            return false;
        }
        self.task_costs.clear();
        self.today_total = 0.0;
        self.crossings.reset();
        true
    }

    /// "$1.23" below $10, else whole dollars.
    pub fn format(cost: f64) -> String {
        if cost < 10.0 {
            format!("${cost:.2}")
        } else {
            format!("${cost:.0}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(BudgetLevel::of(5.0, None), BudgetLevel::Ok);
        assert_eq!(BudgetLevel::of(5.0, Some(0.0)), BudgetLevel::Ok);
        assert_eq!(BudgetLevel::of(7.9, Some(10.0)), BudgetLevel::Ok);
        assert_eq!(BudgetLevel::of(8.0, Some(10.0)), BudgetLevel::Warning);
        assert_eq!(BudgetLevel::of(10.0, Some(10.0)), BudgetLevel::Over);
        assert!(BudgetLevel::Ok < BudgetLevel::Warning && BudgetLevel::Warning < BudgetLevel::Over);
    }

    #[test]
    fn crossing_notifies_once() {
        let mut crossings = BudgetCrossings::default();
        assert!(!crossings.update("day", 5.0, Some(10.0)));
        assert!(!crossings.update("day", 9.0, Some(10.0)));
        assert!(crossings.update("day", 11.0, Some(10.0)));
        assert!(!crossings.update("day", 12.0, Some(10.0)));
        assert_eq!(crossings.levels()["day"], BudgetLevel::Over);
    }

    #[test]
    fn raised_budget_rearms() {
        let mut crossings = BudgetCrossings::default();
        assert!(crossings.update("task:a", 11.0, Some(10.0)));
        assert!(!crossings.update("task:a", 11.0, Some(20.0)));
        assert!(crossings.update("task:a", 21.0, Some(20.0)));
        assert!(!crossings.update("task:b", 50.0, None));
        crossings.reset();
        assert!(crossings.update("task:a", 21.0, Some(20.0)));

        let tab = Id::new();
        let mut budget = AgentBudget::new();
        let notices = budget.apply_tasks(&[(tab, "s".into(), 12.6)], 100.0, Some(10.0), |_| "Claude".into());
        assert_eq!(
            notices,
            vec![BudgetNotice {
                title: "Claude passed its budget".into(),
                body: "≈ $13 of $10".into(),
                tab: Some(tab)
            }]
        );
        assert!(budget.apply_tasks(&[(tab, "s".into(), 13.0)], 100.0, Some(10.0), |_| "Claude".into()).is_empty());
        assert_eq!(budget.task_level(tab, Some(10.0)), BudgetLevel::Over);
        let day = budget.apply_day(4.5, Some(5.0));
        assert_eq!(day, None);
        assert_eq!(budget.level(Some(100.0), Some(5.0)), BudgetLevel::Warning);
        assert_eq!(budget.apply_day(5.5, Some(5.0)).map(|notice| notice.body), Some("Today ≈ $5.50 of $5.00".into()));
        // A new day starts over.
        assert_eq!(budget.apply_tasks(&[(tab, "s".into(), 13.0)], 200.0, Some(10.0), |_| "C".into()).len(), 1);
        assert_eq!(budget.today_total, 0.0);
        assert!(budget.stop());
        assert!(!budget.stop());
    }

    #[test]
    fn format() {
        assert_eq!(AgentBudget::format(1.234), "$1.23");
        assert_eq!(AgentBudget::format(12.6), "$13");
    }
}
