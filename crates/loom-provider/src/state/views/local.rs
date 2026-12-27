use super::*;
impl crate::LocalBackend {
    pub(crate) fn validate_view(&self, key: &loom_api::ViewKey) -> Result<()> {
        let h = &self.0;
        if h.hello.instance_id != key.instance_id
            || h.state.binding(&h.local, &key.view_id)?.1.target != key.terminal_id
        {
            return Err(revoked());
        }
        Ok(())
    }
    pub(crate) fn project(&mut self, view: &str) -> Result<Snapshot> {
        let h = &mut self.0;
        h.state.tick();
        let (id, s) = h.state.binding(&h.local, view)?;
        Ok(h.state.snapshot(id, s)?.data)
    }
    pub fn snapshot(&mut self, view: &str) -> Result<Arc<LocalFrame<Snapshot>>> {
        let h = &mut self.0;
        h.state.tick();
        let (id, s) = h.state.binding(&h.local, view)?;
        h.state.snapshot(id, s).map(Arc::new)
    }
    pub fn image(&self, view: &str, revision: u64, version: u64) -> Result<Arc<LocalImage>> {
        let h = &self.0;
        let (id, s) = h.state.binding(&h.local, view)?;
        h.state
            .pixels(id, s, revision, version)
            .map(|p| Arc::new(LocalImage(p)))
    }
}
