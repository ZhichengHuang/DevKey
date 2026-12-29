#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checkpoint {
    Start,
    Waiting,
    Denied,
    Approved,
    Performing,
    Applied,
    Revoked,
    Finished,
}
