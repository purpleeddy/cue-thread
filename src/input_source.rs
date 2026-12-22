#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSource {
    System,
    Microphone,
}

impl InputSource {
    pub const ALL: [Self; 2] = [Self::System, Self::Microphone];

    pub const fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Microphone => 1,
        }
    }

    pub fn from_raw(raw: u32) -> Option<Self> {
        Self::ALL.get(raw as usize).copied()
    }
}
