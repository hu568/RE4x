//! In-memory task registry (the stateful part of the old `TaskManager`).
//!
//! Pure Rust with no global state or locking: the API layer wraps a
//! [`TaskStore`] in its own `Mutex`. Task ids are 8-character lowercase hex
//! strings (the first 8 hex digits of a UUID v4, like `str(uuid.uuid4())[:8]`),
//! unique among live tasks. At most `max` tasks are retained: when a new task
//! is created and the store is over the limit, the oldest *finished*
//! (`Succeeded`/`Failed`) tasks — in insertion order, as the old `_order` list
//! did — are dropped; `Queued`/`Running` tasks are never evicted. Evicted ids
//! are collected and handed back by [`TaskStore::take_evicted`] so the caller
//! can delete their `TMP/results/<id>` caches.

use std::collections::HashMap;

use crate::api_types::{Stage, TaskResult, TaskState, TaskStatus};

/// Default maximum number of retained tasks (old `TaskManager(max_tasks=100)`).
pub const DEFAULT_MAX_TASKS: usize = 100;

/// Holds the task states plus insertion order for eviction.
#[derive(Debug)]
pub struct TaskStore {
    max: usize,
    /// Insertion order, oldest first. Kept in sync with `tasks`.
    order: Vec<String>,
    tasks: HashMap<String, TaskState>,
    /// Ids removed by eviction since the last `take_evicted`.
    evicted: Vec<String>,
}

impl Default for TaskStore {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_TASKS)
    }
}

impl TaskStore {
    /// Create a store retaining at most *max* tasks (0 is allowed but then
    /// every finished task is evicted as soon as a new task is created).
    pub fn new(max: usize) -> Self {
        Self {
            max,
            order: Vec::new(),
            tasks: HashMap::new(),
            evicted: Vec::new(),
        }
    }

    /// Configured retention limit.
    pub fn max(&self) -> usize {
        self.max
    }

    /// Number of tasks currently retained (including any over-limit active
    /// tasks that could not be evicted).
    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    /// True when no task is retained.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// Generate a fresh unique 8-char lowercase hex id.
    fn fresh_id(&self) -> String {
        loop {
            // `simple()` is 32 lowercase hex chars; the old code took the first
            // 8 chars of the hyphenated uuid4 (identical to the first 8 of hex).
            let candidate = uuid::Uuid::new_v4().simple().to_string();
            let id = candidate[..8].to_string();
            if !self.tasks.contains_key(&id) {
                return id;
            }
        }
    }

    /// Drop the oldest finished tasks while over the retention limit.
    fn evict_over_limit(&mut self) {
        while self.tasks.len() > self.max {
            let victim = self.order.iter().position(|id| {
                matches!(
                    self.tasks.get(id).map(|task| task.status),
                    Some(TaskStatus::Succeeded | TaskStatus::Failed)
                )
            });
            match victim {
                Some(index) => {
                    let id = self.order.remove(index);
                    self.tasks.remove(&id);
                    self.evicted.push(id);
                }
                // Only unfinished tasks remain: they are never evicted.
                None => break,
            }
        }
    }

    /// Register a new queued task and return its id.
    ///
    /// Evicts oldest finished tasks beyond the limit (collecting their ids for
    /// [`TaskStore::take_evicted`]). Initial state: `Queued`/`Queued`, progress
    /// 0, no counts, no results, no error.
    pub fn create(&mut self) -> String {
        let id = self.fresh_id();
        let state = TaskState {
            id: id.clone(),
            status: TaskStatus::Queued,
            stage: Stage::Queued,
            progress: 0,
            stage_done: None,
            stage_total: None,
            results: Vec::new(),
            error: None,
        };
        self.tasks.insert(id.clone(), state);
        self.order.push(id.clone());
        self.evict_over_limit();
        id
    }

    /// Drain the ids evicted since the previous call (for results-dir cleanup).
    pub fn take_evicted(&mut self) -> Vec<String> {
        std::mem::take(&mut self.evicted)
    }

    /// Edit a task in place. Returns `false` (and does nothing) for an unknown id.
    pub fn update(&mut self, id: &str, f: impl FnOnce(&mut TaskState)) -> bool {
        match self.tasks.get_mut(id) {
            Some(task) => {
                f(task);
                true
            }
            None => false,
        }
    }

    /// Cloned snapshot of a task, or `None` for an unknown id.
    pub fn get(&self, id: &str) -> Option<TaskState> {
        self.tasks.get(id).cloned()
    }

    /// True while any retained task is `Queued` or `Running`.
    pub fn has_active(&self) -> bool {
        self.tasks
            .values()
            .any(|task| matches!(task.status, TaskStatus::Queued | TaskStatus::Running))
    }

    /// Remove a task (any status). Returns the removed state when it existed.
    pub fn remove(&mut self, id: &str) -> Option<TaskState> {
        let removed = self.tasks.remove(id);
        if removed.is_some() {
            if let Some(index) = self.order.iter().position(|candidate| candidate == id) {
                self.order.remove(index);
            }
        }
        removed
    }

    /// Report progress for a stage.
    ///
    /// Sets `stage`, `progress` (clamped to 100), `stage_done` and
    /// `stage_total`. A `Queued` task flips to `Running`. Terminal tasks
    /// (`Succeeded`/`Failed`) are ignored so late callbacks cannot revive or
    /// regress them.
    pub fn set_stage(
        &mut self,
        id: &str,
        stage: Stage,
        progress: u32,
        stage_done: Option<u32>,
        stage_total: Option<u32>,
    ) {
        let _ = self.update(id, |task| {
            if matches!(task.status, TaskStatus::Succeeded | TaskStatus::Failed) {
                return;
            }
            if task.status == TaskStatus::Queued {
                task.status = TaskStatus::Running;
            }
            task.stage = stage;
            task.progress = progress.min(100);
            task.stage_done = stage_done;
            task.stage_total = stage_total;
        });
    }

    /// Mark a task succeeded: status `Succeeded`, stage `Done`, progress 100,
    /// the given results, no error and no stage counts.
    pub fn succeed(&mut self, id: &str, results: Vec<TaskResult>) {
        let _ = self.update(id, |task| {
            task.status = TaskStatus::Succeeded;
            task.stage = Stage::Done;
            task.progress = 100;
            task.stage_done = None;
            task.stage_total = None;
            task.results = results;
            task.error = None;
        });
    }

    /// Mark a task failed: status `Failed`, `error = Some(message)`, results
    /// cleared and stage counts reset. The current stage/progress are kept as
    /// the last reported position.
    pub fn fail(&mut self, id: &str, error: impl Into<String>) {
        let message = error.into();
        let _ = self.update(id, |task| {
            task.status = TaskStatus::Failed;
            task.error = Some(message);
            task.results.clear();
            task.stage_done = None;
            task.stage_total = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn is_task_id(id: &str) -> bool {
        id.len() == 8
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    fn result(path: &str) -> TaskResult {
        let filename = path.rsplit('/').next().unwrap_or(path).to_string();
        TaskResult {
            path: path.to_string(),
            filename,
        }
    }

    #[test]
    fn default_limits_and_empty_state() {
        let store = TaskStore::default();
        assert_eq!(store.max(), 100);
        assert_eq!(store.len(), 0);
        assert!(store.is_empty());
        assert!(!store.has_active());
        assert_eq!(store.get("deadbeef"), None);
        assert_eq!(TaskStore::new(5).max(), 5);
    }

    #[test]
    fn create_generates_unique_lowercase_hex_ids_with_initial_state() {
        let mut store = TaskStore::new(1000);
        let mut seen = HashSet::new();
        let mut first = String::new();
        for _ in 0..300 {
            let id = store.create();
            assert!(is_task_id(&id), "bad id: {id}");
            assert!(seen.insert(id.clone()), "duplicate id: {id}");
            if first.is_empty() {
                first = id.clone();
            }
        }
        assert_eq!(store.len(), 300);
        let state = store.get(&first).unwrap();
        assert_eq!(state.id, first);
        assert_eq!(state.status, TaskStatus::Queued);
        assert_eq!(state.stage, Stage::Queued);
        assert_eq!(state.progress, 0);
        assert_eq!(state.stage_done, None);
        assert_eq!(state.stage_total, None);
        assert!(state.results.is_empty());
        assert_eq!(state.error, None);
        assert!(store.has_active());
        // Ids stay unique even after a removal frees slots.
        let second = store.create();
        assert!(seen.insert(second.clone()));
    }

    #[test]
    fn set_stage_flips_queued_to_running_and_updates_counts() {
        let mut store = TaskStore::new(10);
        let id = store.create();
        store.set_stage(&id, Stage::Upscaling, 25, Some(0), Some(10));
        let state = store.get(&id).unwrap();
        assert_eq!(state.status, TaskStatus::Running);
        assert_eq!(state.stage, Stage::Upscaling);
        assert_eq!(state.progress, 25);
        assert_eq!(state.stage_done, Some(0));
        assert_eq!(state.stage_total, Some(10));

        // Later stages update everything; counts can be cleared with None.
        store.set_stage(&id, Stage::UpscalingFrames, 40, Some(4), Some(10));
        store.set_stage(&id, Stage::Merging, 90, Some(8), Some(10));
        store.set_stage(&id, Stage::Merging, 150, None, None);
        let state = store.get(&id).unwrap();
        assert_eq!(state.stage, Stage::Merging);
        assert_eq!(state.progress, 100, "progress is clamped to 100");
        assert_eq!(state.stage_done, None);
        assert_eq!(state.stage_total, None);
        assert_eq!(state.status, TaskStatus::Running);
        // Unknown id is a no-op.
        store.set_stage("00000000", Stage::Done, 100, None, None);
        assert_eq!(store.get("00000000"), None);
    }

    #[test]
    fn succeed_sets_done_state_and_results() {
        let mut store = TaskStore::new(10);
        let id = store.create();
        store.set_stage(&id, Stage::Finalizing, 99, Some(1), Some(1));
        let results = vec![
            result("C:/TMP/results/x/a.png"),
            result("C:/TMP/results/x/b.png"),
        ];
        store.succeed(&id, results.clone());
        let state = store.get(&id).unwrap();
        assert_eq!(state.status, TaskStatus::Succeeded);
        assert_eq!(state.stage, Stage::Done);
        assert_eq!(state.progress, 100);
        assert_eq!(state.results, results);
        assert_eq!(state.results[0].filename, "a.png");
        assert_eq!(state.error, None);
        assert_eq!(state.stage_done, None);
        assert_eq!(state.stage_total, None);
        assert!(!store.has_active());

        // Late stage callbacks cannot move a finished task back to Running.
        store.set_stage(&id, Stage::Upscaling, 10, Some(0), Some(5));
        let state = store.get(&id).unwrap();
        assert_eq!(state.status, TaskStatus::Succeeded);
        assert_eq!(state.stage, Stage::Done);
        assert_eq!(state.progress, 100);
        assert_eq!(state.results, results);
    }

    #[test]
    fn fail_records_error_clears_results_and_counts() {
        let mut store = TaskStore::new(10);
        let id = store.create();
        store.set_stage(&id, Stage::Upscaling, 30, Some(3), Some(10));
        let _ = store.update(&id, |task| task.results = vec![result("x/partial.png")]);
        store.fail(&id, "Model upscale failed: boom");
        let state = store.get(&id).unwrap();
        assert_eq!(state.status, TaskStatus::Failed);
        assert_eq!(state.error.as_deref(), Some("Model upscale failed: boom"));
        assert!(state.results.is_empty());
        assert_eq!(state.stage, Stage::Upscaling);
        assert_eq!(state.progress, 30);
        assert_eq!(state.stage_done, None);
        assert_eq!(state.stage_total, None);
        assert!(!store.has_active());

        // Late stage callbacks cannot revive a failed task.
        store.set_stage(&id, Stage::Finalizing, 100, None, None);
        let state = store.get(&id).unwrap();
        assert_eq!(state.status, TaskStatus::Failed);
        assert_eq!(state.stage, Stage::Upscaling);

        // fail() accepts a String as well; unknown ids do nothing.
        let id2 = store.create();
        store.fail(&id2, String::from("second failure"));
        assert_eq!(
            store.get(&id2).unwrap().error.as_deref(),
            Some("second failure")
        );
        store.fail("ffffffff", "ignored");
        assert_eq!(store.get("ffffffff"), None);
    }

    #[test]
    fn update_is_closed_over_and_reports_missing_ids() {
        let mut store = TaskStore::new(10);
        let id = store.create();
        assert!(store.update(&id, |task| task.progress = 12));
        assert_eq!(store.get(&id).unwrap().progress, 12);
        assert!(store.update(&id, |task| task.status = TaskStatus::Running));
        assert_eq!(store.get(&id).unwrap().status, TaskStatus::Running);
        assert!(store.has_active());
        assert!(!store.update("00000000", |task| task.progress = 99));
    }

    #[test]
    fn remove_drops_task_from_state_and_eviction_order() {
        let mut store = TaskStore::new(10);
        let a = store.create();
        let b = store.create();
        let c = store.create();
        let removed = store.remove(&b).unwrap();
        assert_eq!(removed.id, b);
        assert_eq!(store.get(&b), None);
        assert_eq!(store.remove(&b), None);
        assert_eq!(store.len(), 2);
        // Removing tasks leaves the store in a coherent active state.
        store.succeed(&a, vec![]);
        store.fail(&c, "x");
        assert!(!store.has_active());
        // After removals, fresh ids never reuse removed ones by construction.
        let d = store.create();
        assert_ne!(d, a);
        assert_ne!(d, b);
        assert_ne!(d, c);
    }

    #[test]
    fn evicts_oldest_finished_tasks_beyond_limit_only() {
        let mut store = TaskStore::new(2);
        let t1 = store.create();
        let t2 = store.create();
        assert_eq!(store.len(), 2);

        // Active tasks are never evicted even though the store is over limit.
        let t3 = store.create();
        assert_eq!(store.len(), 3);
        assert!(store.take_evicted().is_empty());
        assert!(store.get(&t1).is_some());
        assert!(store.get(&t2).is_some());
        assert!(store.get(&t3).is_some());

        // Finishing t2 (not the oldest) makes it the only evictable victim.
        store.succeed(&t2, vec![]);
        let t4 = store.create();
        assert_eq!(store.take_evicted(), vec![t2.clone()]);
        assert_eq!(store.get(&t2), None);
        assert!(store.get(&t1).is_some());
        assert!(store.get(&t3).is_some());
        assert!(store.get(&t4).is_some());
        assert_eq!(store.len(), 3);

        // Still over limit, but t1/t3/t4/t5 are all active → nothing else goes.
        let t5 = store.create();
        assert!(store.take_evicted().is_empty());
        assert_eq!(store.len(), 4);
        assert!(store.get(&t5).is_some());

        // Now finish t1; creating t6 evicts t1 (older in insertion order than
        // any other finished task) and stops when only active tasks remain.
        store.fail(&t1, "bad");
        let t6 = store.create();
        assert_eq!(store.take_evicted(), vec![t1.clone()]);
        assert!(store.get(&t1).is_none());
        assert!(store.get(&t3).is_some());
        assert!(store.get(&t4).is_some());
        assert!(store.get(&t5).is_some());
        assert!(store.get(&t6).is_some());
        assert_eq!(store.len(), 4);
    }

    #[test]
    fn eviction_order_is_insertion_order_not_completion_order() {
        let mut store = TaskStore::new(2);
        let t1 = store.create();
        let t2 = store.create();
        let t3 = store.create(); // over limit but all active
        // t3 finishes first, then t1 (inserted before t3).
        store.succeed(&t3, vec![]);
        store.fail(&t1, "x");
        let t4 = store.create();
        // Oldest finished in insertion order is t1, then t3.
        assert_eq!(store.take_evicted(), vec![t1.clone(), t3.clone()]);
        assert_eq!(store.get(&t1), None);
        assert_eq!(store.get(&t3), None);
        assert!(store.get(&t2).is_some());
        assert!(store.get(&t4).is_some());
        assert_eq!(store.len(), 2);
        // take_evicted drains.
        assert!(store.take_evicted().is_empty());
    }

    #[test]
    fn default_limit_evicts_only_the_overflowing_finished_tasks() {
        let mut store = TaskStore::default();
        let mut ids = Vec::new();
        for _ in 0..100 {
            ids.push(store.create());
        }
        assert_eq!(store.len(), 100);
        for id in &ids {
            store.succeed(id, vec![]);
        }
        let extra = store.create();
        assert_eq!(store.len(), 100);
        assert_eq!(store.take_evicted(), vec![ids[0].clone()]);
        assert!(store.get(&ids[0]).is_none());
        assert!(store.get(&ids[1]).is_some());
        assert!(store.get(&extra).is_some());
        // `extra` is queued (active), so creating another task evicts ids[1],
        // not `extra`.
        let extra2 = store.create();
        assert_eq!(store.take_evicted(), vec![ids[1].clone()]);
        assert!(store.get(&extra).is_some());
        assert!(store.get(&extra2).is_some());
    }

    #[test]
    fn zero_limit_evicts_every_finished_task_on_next_create() {
        let mut store = TaskStore::new(0);
        let a = store.create();
        let b = store.create();
        // Both active, retained over the limit.
        assert_eq!(store.len(), 2);
        assert!(store.take_evicted().is_empty());
        store.succeed(&a, vec![]);
        store.fail(&b, "x");
        let c = store.create();
        assert_eq!(store.take_evicted(), vec![a.clone(), b.clone()]);
        assert_eq!(store.len(), 1);
        assert!(store.get(&c).is_some());
        // c is active so it stays even though max is 0.
        let d = store.create();
        assert!(store.take_evicted().is_empty());
        assert_eq!(store.len(), 2);
        assert!(store.get(&c).is_some());
        assert!(store.get(&d).is_some());
    }
}
