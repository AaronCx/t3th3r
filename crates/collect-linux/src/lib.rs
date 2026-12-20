use t3th3r_proto::v1::{Collector, Platform, Snapshot};

pub struct LinuxCollector;

impl Collector for LinuxCollector {
    fn collect(&self) -> Snapshot {
        Snapshot::new(Platform::Linux)
    }
}
