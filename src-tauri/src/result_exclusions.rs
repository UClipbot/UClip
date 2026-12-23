//! Search masks are in-memory snapshots. A new search never inherits a mask.
//! Pagination and bulk actions must identify the same snapshot that produced the rows.
use serde::Deserialize;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};
use uclip_core::{AppError, ErrorCode};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Exclusions {
    generation: u64,
    ids: Vec<String>,
}

type BoundMask = (u64, Arc<HashSet<String>>);

// The background AI session and the ordinary list can be browsed alternately.
#[derive(Default)]
pub(crate) struct ResultExclusions(Mutex<[Option<BoundMask>; 2]>);

fn conflict() -> AppError {
    AppError::new(ErrorCode::Conflict)
}

impl ResultExclusions {
    pub(crate) fn bind(
        &self,
        mask: Exclusions,
        ai: bool,
    ) -> Result<Arc<HashSet<String>>, AppError> {
        if mask.ids.is_empty()
            || mask.generation == 0
            || mask.ids.iter().any(|id| uuid::Uuid::parse_str(id).is_err())
        {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let mut slots = self.0.lock().map_err(|_| conflict())?;
        let current = &mut slots[usize::from(ai)];
        if let Some((generation, ids)) = current.as_ref() {
            if mask.generation < *generation {
                return Err(conflict());
            }
            if mask.generation == *generation {
                if ids.len() != mask.ids.len() || !mask.ids.iter().all(|id| ids.contains(id)) {
                    return Err(conflict());
                }
                return Ok(ids.clone());
            }
        }
        let ids = Arc::new(mask.ids.into_iter().collect::<HashSet<_>>());
        *current = Some((mask.generation, ids.clone()));
        Ok(ids)
    }

    pub(crate) fn snapshot(
        &self,
        generation: Option<u64>,
    ) -> Result<Option<Arc<HashSet<String>>>, AppError> {
        let Some(generation) = generation else {
            return Ok(None);
        };
        let current = self.0.lock().map_err(|_| conflict())?;
        let (_, ids) = current
            .iter()
            .flatten()
            .find(|(key, _)| *key == generation)
            .ok_or_else(conflict)?;
        Ok(Some(ids.clone()))
    }

    pub(crate) fn check<'a>(
        &self,
        generation: Option<u64>,
        mut targets: impl Iterator<Item = &'a str>,
    ) -> Result<(), AppError> {
        let Some(ids) = self.snapshot(generation)? else {
            return Ok(());
        };
        if targets.any(|id| ids.contains(id)) {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_result_can_use_an_excluded_clip_and_stale_batches_fail_closed() {
        let masks = ResultExclusions::default();
        let id = uuid::Uuid::new_v4().to_string();
        let other = uuid::Uuid::new_v4().to_string();
        let bind = |generation, id: &String| {
            masks.bind(
                Exclusions {
                    generation,
                    ids: vec![id.clone()],
                },
                false,
            )
        };
        bind(1, &id).unwrap();
        assert!(masks
            .check(Some(1), [other.as_str(), &id].into_iter())
            .is_err());
        assert!(masks.check(Some(1), [other.as_str()].into_iter()).is_ok());
        assert!(masks.check(None, [id.as_str()].into_iter()).is_ok());
        assert!(bind(1, &other).is_err());
        bind(2, &other).unwrap();
        assert!(masks.check(Some(2), [id.as_str()].into_iter()).is_ok());
        assert!(masks.check(Some(1), [other.as_str()].into_iter()).is_err());
        assert!(bind(1, &id).is_err());
    }
}
