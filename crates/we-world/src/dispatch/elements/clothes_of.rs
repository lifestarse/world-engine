use super::*;

impl<S: EventStore> Engine<S> {
    pub(in super::super) fn clothes_of(&mut self, who: ActorId) -> Option<&mut Clothing> {
        let body = self.st.people.get_mut(who.person()?)?.body.as_mut()?;
        Some(&mut body.clothing)
    }
}
