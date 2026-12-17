use grana_exec::Cancel;
use grana_gpu::{Consumer, Headless, health};
use grana_optics::{KernelBank, PsfParams};
use grana_restore::{Job, JointGrid, JointView, Restorer};
use grana_volume::Spacing;

fn bank() -> KernelBank {
    KernelBank::new(
        PsfParams::new(1.4, 0.52, 1.515, 1.33, 0.0),
        Spacing::new(1.0, 1.0, 1.0),
        1,
    )
}

fn voxels(dims: [u32; 3]) -> usize {
    dims[0] as usize * dims[1] as usize * dims[2] as usize
}

#[test]
fn a_restore_releases_the_workspace_it_pooled() {
    let Ok(restorer) = Restorer::graphics() else {
        return;
    };
    let Ok(headless) = Headless::shared() else {
        return;
    };
    let ledger = headless.ledger();
    assert_eq!(ledger.claimed(Consumer::Restore), 0);
    let dims = [16, 16, 8];
    let source = vec![0.1f32; voxels(dims)];
    let restored = restorer
        .restore(dims, &source, &bank(), 0, 3, &Cancel::default())
        .expect("the small restore runs");
    assert_eq!(restored.len(), source.len());
    assert_eq!(
        ledger.claimed(Consumer::Restore),
        0,
        "the pooled restore workspace releases its graphics claim when the task ends"
    );
    assert!(health().is_none(), "the device stays healthy");
}

#[test]
fn an_over_budget_restore_fails_cleanly_and_recovers() {
    let Ok(restorer) = Restorer::graphics() else {
        return;
    };
    let Ok(headless) = Headless::shared() else {
        return;
    };
    let ledger = headless.ledger();
    let spare = ledger.spare();
    let leave = 64 << 10;
    if spare <= leave + (1 << 20) {
        return;
    }
    let pressure = ledger
        .claim(Consumer::Inference, spare - leave)
        .expect("an inference claim consumes the spare allowance");
    let dims = [24, 24, 8];
    let source = vec![0.1f32; voxels(dims)];
    let error = restorer
        .restore(dims, &source, &bank(), 0, 2, &Cancel::default())
        .expect_err("a restore above the remaining allowance fails");
    assert!(
        error.contains("graphics memory"),
        "the failure names the graphics allowance: {error}"
    );
    assert_eq!(ledger.claimed(Consumer::Restore), 0);
    assert!(
        health().is_none(),
        "the over-budget failure is not a device loss"
    );
    drop(pressure);
    let restored = restorer
        .restore(dims, &source, &bank(), 0, 2, &Cancel::default())
        .expect("the restore recovers once the other claim releases");
    assert_eq!(restored.len(), source.len());
    assert_eq!(ledger.claimed(Consumer::Restore), 0);
    assert!(
        health().is_none(),
        "the device stays healthy after recovery"
    );
}

#[test]
fn a_cancelled_joint_restore_releases_its_claim() {
    let Ok(restorer) = Restorer::graphics() else {
        return;
    };
    let Ok(headless) = Headless::shared() else {
        return;
    };
    let ledger = headless.ledger();
    let dims = [8, 8, 8];
    let source = vec![0.2f32; voxels(dims)];
    let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let kernel = [1.0f32 / 27.0; 27];
    let view = JointView::new(
        dims,
        [1.0, 1.0, 1.0],
        source.as_slice(),
        [3, 3, 3],
        &kernel,
        identity,
        [0.0; 3],
        identity,
        [0.0; 3],
    );
    let shared = JointGrid::new(dims, [1.0; 3], [0.0; 3]);
    let cancel = Cancel::new();
    cancel.trigger();
    assert!(
        restorer
            .joint_restore(
                &shared,
                source.clone(),
                std::slice::from_ref(&view),
                2,
                0.0,
                &cancel
            )
            .is_err(),
        "a cancelled joint restore reports its cancellation"
    );
    assert_eq!(
        ledger.claimed(Consumer::Restore),
        0,
        "the cancelled joint restore releases its graphics claim"
    );
    assert!(
        health().is_none(),
        "the cancelled restore keeps the device healthy"
    );
}

#[test]
fn a_restore_batch_reports_each_job_and_keeps_the_ledger_balanced() {
    let Ok(restorer) = Restorer::graphics() else {
        return;
    };
    let Ok(headless) = Headless::shared() else {
        return;
    };
    let ledger = headless.ledger();
    let dims = [12, 12, 6];
    let sources = [vec![0.1f32; voxels(dims)], vec![0.2f32; voxels(dims)]];
    let jobs = sources
        .iter()
        .map(|source| Job {
            dims,
            source,
            first_plane: 0,
            iterations: 2,
        })
        .collect::<Vec<_>>();
    let restored = restorer
        .restore_batch(&bank(), &jobs, &Cancel::default())
        .expect("the multi-job restore runs");
    assert_eq!(restored.len(), jobs.len());
    assert!(restored.iter().all(|values| values.len() == voxels(dims)));
    assert_eq!(ledger.claimed(Consumer::Restore), 0);
    assert!(health().is_none());
}

#[test]
fn a_cancelled_restore_batch_releases_its_claims_and_recovers() {
    let Ok(restorer) = Restorer::graphics() else {
        return;
    };
    let Ok(headless) = Headless::shared() else {
        return;
    };
    let ledger = headless.ledger();
    let dims = [12, 12, 6];
    let sources = [vec![0.1f32; voxels(dims)], vec![0.2f32; voxels(dims)]];
    let jobs = sources
        .iter()
        .map(|source| Job {
            dims,
            source,
            first_plane: 0,
            iterations: 2,
        })
        .collect::<Vec<_>>();
    let cancel = Cancel::new();
    cancel.trigger();
    let error = restorer
        .restore_batch(&bank(), &jobs, &cancel)
        .expect_err("a cancelled batch restore reports cancellation");
    assert!(
        error.contains("cancelled"),
        "the error names cancellation: {error}"
    );
    assert_eq!(ledger.claimed(Consumer::Restore), 0);
    assert!(health().is_none());
    let restored = restorer
        .restore_batch(&bank(), &jobs, &Cancel::new())
        .expect("the restore recovers after a cancelled batch");
    assert_eq!(restored.len(), jobs.len());
    assert_eq!(ledger.claimed(Consumer::Restore), 0);
    assert!(health().is_none());
}

#[test]
fn a_running_restore_batch_cancels_between_iterations_and_cleans_up() {
    let Ok(restorer) = Restorer::graphics() else {
        return;
    };
    let Ok(headless) = Headless::shared() else {
        return;
    };
    let ledger = headless.ledger();
    let dims = [64, 64, 48];
    let source = vec![0.1f32; voxels(dims)];
    let jobs = [Job {
        dims,
        source: &source,
        first_plane: 0,
        iterations: 1000,
    }];
    let cancel = Cancel::new();
    let token = cancel.clone();
    let trigger = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(5));
        token.trigger();
    });
    let outcome = restorer.restore_batch(&bank(), &jobs, &cancel);
    trigger.join().expect("the cancellation trigger finishes");
    let error = outcome.expect_err("the long restore stops on cancellation");
    assert!(
        error.contains("cancelled"),
        "the stopped restore names cancellation: {error}"
    );
    assert_eq!(ledger.claimed(Consumer::Restore), 0);
    assert!(health().is_none());
}
