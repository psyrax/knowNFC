#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capture {
    pub version: u8,
    pub board_revision: String,
    pub meta: Vec<Meta>,
    pub regions: Vec<Region>,
    pub issues: Vec<ReadIssue>,
    pub complete: bool,
    /// Accepted ASCII frames, in arrival order, without their LF delimiters.
    pub raw_events: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub key: String,
    /// The original wire value, including any leading zeros in hex fields.
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub kind: String,
    pub offset: u32,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadIssue {
    pub code: String,
    pub kind: String,
}
