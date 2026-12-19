#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checkpoint {
    Start,
    Waiting,
    Approved,
    Performing,
    Applied,
    Revoked,
    Finished,
}
