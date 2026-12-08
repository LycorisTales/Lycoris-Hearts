//! Window 20 manager phases.
//! Readiness is reported by the animation code, never inferred from elapsed time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    #[default]
    Idle,
    Select,
    Confirm,
    Out,
    In,
    Breakup,
    Pending,
    End,
    Done,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Action {
    InOut {
        incoming: u16,
        outgoing: u16,
        force: bool,
    },
    Breakup {
        force: bool,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EventParty {
    pub phase: Phase,
    pub incoming: u16,
    pub outgoing: u16,

    pub settled: Option<bool>,
    pub pending: Option<Action>,
}
impl EventParty {
    pub fn fold_digest(&self, mut word: impl FnMut(u32)) {
        word(self.phase as u32);
        word(u32::from(self.incoming));
        word(u32::from(self.outgoing));
        word(self.settled.map_or(0, |v| u32::from(v) + 1));
        match self.pending {
            None => word(0),
            Some(Action::InOut {
                incoming,
                outgoing,
                force,
            }) => {
                word(1);
                word(u32::from(incoming));
                word(u32::from(outgoing));
                word(u32::from(force));
            }
            Some(Action::Breakup { force }) => {
                word(2);
                word(u32::from(force));
            }
        }
    }
}
