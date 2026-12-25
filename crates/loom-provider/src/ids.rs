//! The instance owns a contiguous issuance range. Failed launches never
//! advance it. Expired IDs can be recognized without keeping tombstones.
use uuid::Uuid;
#[derive(Default)]
pub(crate) struct Issued(u64);
impl Issued {
    fn format(instance: &str, n: u64) -> String {
        let mut id = *Uuid::parse_str(instance)
            .expect("internal instance UUID")
            .as_bytes();
        id[6] = (id[6] & 0x0f) | 0x80;
        id[8..].copy_from_slice(&(n | 1 << 63).to_be_bytes());
        format!("t_{instance}_{}", Uuid::from_bytes(id))
    }
    pub fn next(&self, instance: &str) -> String {
        Self::format(instance, self.0 + 1)
    }
    pub fn commit(&mut self) {
        self.0 += 1;
    }
    pub fn contains(&self, instance: &str, id: &str, uuid: Uuid) -> bool {
        let seq = uuid.as_u64_pair().1 & ((1 << 62) - 1);
        seq > 0 && seq <= self.0 && Self::format(instance, seq) == id
    }
}
