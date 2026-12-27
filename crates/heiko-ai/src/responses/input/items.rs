//! Shared snapshots of selected Responses input. On an append, copy the
//! page references and at most one partial page. A sent body can retain
//! its exact baseline while the session builds the next request.

use std::{
    ops::Deref,
    sync::{Arc, OnceLock},
};

use serde_json::Value;

const PAGE: usize = 64;
type Item = Arc<Value>;
type Page = Arc<Vec<Item>>;

#[derive(Debug, Default)]
struct Pages {
    pages: Vec<Page>,
    len: usize,
    contiguous: OnceLock<Vec<Item>>,
}

impl Clone for Pages {
    fn clone(&self) -> Self {
        Self {
            pages: self.pages.clone(),
            len: self.len,
            contiguous: OnceLock::new(),
        }
    }
}

/// Immutable input items. Clones and delta views share the pages.
/// [`Self::iter`] and [`Self::len`] avoid flattening them. Asking for a
/// contiguous slice materializes a flat array of references on demand.
#[derive(Clone, Debug, Default)]
pub struct InputItems {
    data: Arc<Pages>,
    start: usize,
}

impl InputItems {
    pub fn len(&self) -> usize {
        self.data.len - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.data.len
    }

    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = &Item> + DoubleEndedIterator {
        (self.start..self.data.len)
            .map(|i| &self.data.pages[i / PAGE][i % PAGE])
    }

    pub fn as_slice(&self) -> &[Item] {
        match self.data.pages.as_slice() {
            [] => &[],
            [only] => &only[self.start..],
            pages => &self.data.contiguous.get_or_init(|| {
                let mut flat = Vec::with_capacity(self.data.len);
                for page in pages {
                    flat.extend_from_slice(page);
                }
                flat
            })[self.start..],
        }
    }

    pub(crate) fn suffix(&self, at: usize) -> Self {
        assert!(at <= self.len());
        Self {
            data: self.data.clone(),
            start: self.start + at,
        }
    }

    pub(crate) fn has_prefix(&self, before: &Self) -> bool {
        if before.len() > self.len() {
            return false;
        }
        if self.start != 0 || before.start != 0 {
            return self.iter().zip(before.iter()).all(|(a, b)| a == b);
        }
        Arc::ptr_eq(&self.data, &before.data)
            || self
                .data
                .pages
                .iter()
                .zip(&before.data.pages)
                .all(|(a, b)| Arc::ptr_eq(a, b) || a.starts_with(b))
    }

    pub(crate) fn append(&mut self, items: impl IntoIterator<Item = Item>) {
        self.rewrite(self.len(), items);
    }

    /// Only the cache writes, always from an unsliced snapshot.
    pub(super) fn rewrite(
        &mut self,
        at: usize,
        items: impl IntoIterator<Item = Item>,
    ) {
        assert_eq!(self.start, 0);
        assert!(at <= self.len());
        let data = Arc::make_mut(&mut self.data);
        data.contiguous.take();
        data.pages.truncate(at.div_ceil(PAGE));
        data.len = at;
        if !at.is_multiple_of(PAGE) {
            Arc::make_mut(data.pages.last_mut().expect("partial page"))
                .truncate(at % PAGE);
        }
        for item in items {
            if data.len.is_multiple_of(PAGE) {
                data.pages.push(Arc::new(Vec::with_capacity(PAGE)));
            }
            Arc::make_mut(data.pages.last_mut().expect("nonempty")).push(item);
            data.len += 1;
        }
    }
}

impl serde::Serialize for InputItems {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(Arc::as_ref))
    }
}

impl From<Vec<Item>> for InputItems {
    fn from(items: Vec<Item>) -> Self {
        let len = items.len();
        if len <= PAGE {
            let pages = if len == 0 {
                Vec::new()
            } else {
                vec![Arc::new(items)]
            };
            return Self {
                data: Arc::new(Pages {
                    pages,
                    len,
                    contiguous: OnceLock::new(),
                }),
                start: 0,
            };
        }
        let mut result = Self::default();
        result.rewrite(0, items);
        result
    }
}

impl Deref for InputItems {
    type Target = [Item];
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl PartialEq for InputItems {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.has_prefix(other)
    }
}
