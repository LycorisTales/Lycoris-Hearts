use super::*;

impl<T: Clone + PartialEq> EquipmentList<T> {
    pub(crate) fn elements_mut(&mut self) -> &mut Vec<EquipmentElement<T>> {
        &mut self.elements
    }
}
