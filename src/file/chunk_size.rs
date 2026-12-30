// Miku Push! Server is the backend behind Miku Push!
// Copyright (C) 2025  Miku Push! Team
// 
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
// 
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
// 
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub trait ChunkedUploadSizeAccumulator: Clone {
    fn accumulate(&self, id: Uuid, size: u64) -> u64;
    fn get_total(&self, id: Uuid) -> Option<u64>;
    fn remove(&self, id: Uuid);
}

#[derive(Clone, Default)]
pub struct InMemoryChunkedUploadSizeAccumulator {
    state: Arc<Mutex<HashMap<Uuid, u64>>>,
}

impl InMemoryChunkedUploadSizeAccumulator {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ChunkedUploadSizeAccumulator for InMemoryChunkedUploadSizeAccumulator {
    fn accumulate(&self, id: Uuid, size: u64) -> u64 {
        let mut state = self.state.lock().unwrap();
        let size = state.entry(id).and_modify(|s| *s += size).or_insert(size);
        *size
    }

    fn get_total(&self, id: Uuid) -> Option<u64> {
        let state = self.state.lock().unwrap();
        state.get(&id).copied()
    }

    fn remove(&self, id: Uuid) {
        let mut state = self.state.lock().unwrap();
        state.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_totals_only_between_clones() {
        let first = InMemoryChunkedUploadSizeAccumulator::new();
        let second = InMemoryChunkedUploadSizeAccumulator::new();
        let id = Uuid::new_v4();
        first.clone().accumulate(id, 100);
        assert_eq!(first.get_total(id), Some(100));
        assert_eq!(second.get_total(id), None);
    }

    #[test]
    fn test_in_memory_accumulate() {
        let accumulator = InMemoryChunkedUploadSizeAccumulator::new();
        let id = Uuid::new_v4();

        let size = accumulator.accumulate(id, 100);
        assert_eq!(100, size);

        let size = accumulator.accumulate(id, 100);
        assert_eq!(200, size);
    }

    #[test]
    fn test_in_memory_get_total() {
        let accumulator = InMemoryChunkedUploadSizeAccumulator::new();
        let id = Uuid::new_v4();

        let size = accumulator.accumulate(id, 100);
        assert_eq!(100, size);

        let size = accumulator.get_total(id);
        assert_eq!(100, size.unwrap());
    }

    #[test]
    fn test_in_memory_get_total_not_exist() {
        let accumulator = InMemoryChunkedUploadSizeAccumulator::new();
        let id = Uuid::new_v4();

        let size = accumulator.get_total(id);
        assert_eq!(None, size);
    }

    #[test]
    fn test_in_memory_remove() {
        let accumulator = InMemoryChunkedUploadSizeAccumulator::new();
        let id = Uuid::new_v4();

        let size = accumulator.accumulate(id, 100);
        assert_eq!(100, size);

        accumulator.remove(id);
        let size = accumulator.get_total(id);
        assert_eq!(None, size);
    }
}