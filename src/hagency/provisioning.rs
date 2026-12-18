//! A local Agent being set up, shown as a live card at the top of Local
//! agents until the real Agent card replaces it.
//!
//! Both ways of creating one report here: the Agents panel's own form and the
//! Create agent dialog. Each sends [`AgentProvisioningAction`] when it starts,
//! whenever its step changes and when it ends; the panel keeps the latest one
//! per task and draws it.

/// The step a setup is on, or how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvisioningStage {
    /// 1/4: the Agent's account and record.
    Identity,
    /// 2/4: its workspace, permissions and model.
    Configure,
    /// 3/4: its service on this device.
    StartService,
    /// 4/4: the owner's private chat with it.
    PrivateRoom,
    Succeeded { agent_id: Option<String> },
    Failed { message: String },
}

impl ProvisioningStage {
    /// The live step line, not yet translated.
    pub fn text(&self) -> &str {
        match self {
            Self::Identity => "1/4 Creating Agent identity…",
            Self::Configure => "2/4 Configuring workspace and model…",
            Self::StartService => "3/4 Starting local Agent service…",
            Self::PrivateRoom => "4/4 Creating private chat room…",
            Self::Succeeded { .. } => "Agent created. Loading its card…",
            Self::Failed { message } => message,
        }
    }
    pub fn running(&self) -> bool {
        !matches!(self, Self::Succeeded { .. } | Self::Failed { .. })
    }
    /// The stage of a quick setup step (see `simple_agent::SetupProgress`).
    pub fn of_setup_step(step: Option<&str>) -> Self {
        match step {
            Some("use-local-login" | "models" | "read-model" | "save-model" | "agent-policy" | "save-policy") => Self::Configure,
            Some("start-service" | "agent-details" | "assign-device") => Self::StartService,
            Some("owner-direct") => Self::PrivateRoom,
            _ => Self::Identity,
        }
    }
}

/// One setup's latest state, for the account `identity`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentProvisioningAction {
    pub identity: String,
    /// Unique per setup: `panel:<n>` or `dialog:<n>`.
    pub task: String,
    pub display_name: String,
    pub runtime_label: String,
    pub model_label: String,
    pub stage: ProvisioningStage,
}

impl AgentProvisioningAction {
    /// Whether the Create agent dialog started it (Recreate reopens that).
    pub fn from_dialog(&self) -> bool {
        self.task.starts_with("dialog:")
    }
}

/// The setups a panel shows, newest first.
#[derive(Clone, Debug, Default)]
pub struct Provisioning {
    cards: Vec<AgentProvisioningAction>,
}

impl Provisioning {
    pub fn cards(&self) -> &[AgentProvisioningAction] {
        &self.cards
    }
    pub fn len(&self) -> usize {
        self.cards.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }
    pub fn get(&self, task: &str) -> Option<&AgentProvisioningAction> {
        self.cards.iter().find(|card| card.task == task)
    }
    /// Keep the latest state of `update`'s task. A finished setup does not
    /// start running again from a late step report.
    pub fn update(&mut self, update: &AgentProvisioningAction) {
        match self.cards.iter_mut().find(|card| card.task == update.task) {
            Some(card) if !card.stage.running() && update.stage.running() => {}
            Some(card) => *card = update.clone(),
            None => self.cards.insert(0, update.clone()),
        }
    }
    pub fn remove(&mut self, task: &str) {
        self.cards.retain(|card| card.task != task);
    }
    /// The Agents list was read again: a created Agent it now holds has its
    /// own card, and a creation that named no Agent has nothing to wait for.
    pub fn agents_listed(&mut self, has_agent: impl Fn(&str) -> bool) {
        self.cards.retain(|card| match &card.stage {
            ProvisioningStage::Succeeded { agent_id: Some(id) } => !has_agent(id),
            ProvisioningStage::Succeeded { agent_id: None } => false,
            _ => true,
        });
    }
    /// The panel now shows `identity`: another account's setups go.
    pub fn keep_account(&mut self, identity: &str) {
        self.cards.retain(|card| card.identity == identity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(task: &str, stage: ProvisioningStage) -> AgentProvisioningAction {
        AgentProvisioningAction {
            identity: "@me:s".into(),
            task: task.into(),
            display_name: "Helper".into(),
            runtime_label: "Codex".into(),
            model_label: "gpt-5.4".into(),
            stage,
        }
    }

    #[test]
    fn a_setup_advances_and_is_replaced_by_the_real_card() {
        let mut shown = Provisioning::default();
        shown.update(&card("panel:1", ProvisioningStage::Identity));
        shown.update(&card("dialog:2", ProvisioningStage::Configure));
        assert_eq!(shown.cards()[0].task, "dialog:2", "newest first");
        shown.update(&card("panel:1", ProvisioningStage::PrivateRoom));
        assert_eq!(shown.get("panel:1").unwrap().stage.text(), "4/4 Creating private chat room…");
        shown.update(&card("panel:1", ProvisioningStage::Succeeded { agent_id: Some("a1".into()) }));
        // A late step report does not bring it back.
        shown.update(&card("panel:1", ProvisioningStage::StartService));
        assert!(!shown.get("panel:1").unwrap().stage.running());
        // Kept until a list holds the Agent.
        shown.agents_listed(|_| false);
        assert_eq!(shown.len(), 2);
        shown.agents_listed(|id| id == "a1");
        assert_eq!(shown.len(), 1);
        assert_eq!(shown.cards()[0].task, "dialog:2");
        // A failure stays, with its message, until closed.
        shown.update(&card("dialog:2", ProvisioningStage::Failed { message: "No login".into() }));
        shown.agents_listed(|_| true);
        assert_eq!(shown.get("dialog:2").unwrap().stage.text(), "No login");
        shown.update(&AgentProvisioningAction { identity: "@other:s".into(), ..card("dialog:3", ProvisioningStage::Identity) });
        shown.keep_account("@me:s");
        assert_eq!(shown.len(), 1);
        shown.remove("dialog:2");
        assert!(shown.is_empty());
    }

    #[test]
    fn quick_setup_steps_map_to_four_stages() {
        assert_eq!(ProvisioningStage::of_setup_step(None), ProvisioningStage::Identity);
        assert_eq!(ProvisioningStage::of_setup_step(Some("create-agent")), ProvisioningStage::Identity);
        assert_eq!(ProvisioningStage::of_setup_step(Some("save-model")), ProvisioningStage::Configure);
        assert_eq!(ProvisioningStage::of_setup_step(Some("start-service")), ProvisioningStage::StartService);
        assert_eq!(ProvisioningStage::of_setup_step(Some("owner-direct")), ProvisioningStage::PrivateRoom);
    }
}
