//! Colonne inferite: identita', inizializzazione e ordinamento condivisi.
use crate::{ColType, ObservedValueClass, TypeAccumulator};
use plenora_io_core::descriptor::ColumnOrder;
use std::{
    collections::HashMap,
    hash::Hash,
    ops::{Index, IndexMut},
};

pub struct InferredColumns<K> {
    indices: HashMap<K, usize>,
    names: Vec<K>,
    values: Vec<TypeAccumulator>,
}
impl<K> Default for InferredColumns<K> {
    fn default() -> Self {
        Self {
            indices: HashMap::new(),
            names: Vec::new(),
            values: Vec::new(),
        }
    }
}
impl<K: Clone + Eq + Hash + Ord> InferredColumns<K> {
    #[must_use]
    pub fn seeded(fields: impl IntoIterator<Item = (K, ObservedValueClass)>) -> Self {
        let mut columns = Self::default();
        for (name, initial) in fields {
            let index = columns.ensure(name);
            columns.values[index] = TypeAccumulator::default();
            columns.values[index].observe(initial);
        }
        columns
    }
    pub fn ensure(&mut self, name: K) -> usize {
        if let Some(&index) = self.indices.get(&name) {
            return index;
        }
        let index = self.values.len();
        self.indices.insert(name.clone(), index);
        self.names.push(name);
        self.values.push(TypeAccumulator::default());
        index
    }
    #[must_use]
    pub const fn indices(&self) -> &HashMap<K, usize> {
        &self.indices
    }
    #[must_use]
    pub fn names(&self) -> &[K] {
        &self.names
    }
    pub fn at_mut(&mut self, index: usize) -> Option<&mut TypeAccumulator> {
        self.values.get_mut(index)
    }
    #[must_use]
    pub fn get(&self, name: &K) -> Option<&TypeAccumulator> {
        self.indices.get(name).and_then(|&i| self.values.get(i))
    }
    pub fn get_mut(&mut self, name: &K) -> Option<&mut TypeAccumulator> {
        self.indices.get(name).and_then(|&i| self.values.get_mut(i))
    }
    #[must_use]
    pub const fn len(&self) -> usize {
        self.values.len()
    }
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
    #[must_use]
    pub fn into_columns(self, order: ColumnOrder) -> Vec<(K, ColType)> {
        let mut columns: Vec<_> = self
            .names
            .into_iter()
            .zip(self.values)
            .map(|(key, value)| (key, value.column_type()))
            .collect();
        if order == ColumnOrder::Name {
            columns.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        }
        columns
    }
}
impl InferredColumns<String> {
    pub fn index_for(&mut self, name: &str) -> usize {
        if let Some(&index) = self.indices.get(name) {
            return index;
        }
        self.ensure(name.to_owned())
    }
}
impl<K> Index<usize> for InferredColumns<K> {
    type Output = TypeAccumulator;
    fn index(&self, index: usize) -> &Self::Output {
        &self.values[index]
    }
}
impl<K> IndexMut<usize> for InferredColumns<K> {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        &mut self.values[index]
    }
}
