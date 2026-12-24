use std::cell::Cell;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use crate::sentence::SentenceScorer;

use super::WakeSlot;

/// 一次打分任务：前文与一批文本。
struct Job {
    context: String,
    texts: Vec<String>,
}

/// 打好的分，与任务一一对应。
pub(crate) struct Scored {
    /// 提交序号，用来判断还有没有在算。
    pub serial: u64,
    pub context: String,
    pub texts: Vec<String>,
    pub scores: Vec<f64>,
}

/// 后台打分线程：模型前向要几十毫秒，不能放在按键回调里。
/// 任务排队时只算最新的一条（旧的对应已经过去的输入状态）；线程随本结构一起结束。
pub(crate) struct RescoreWorker {
    jobs: Sender<(u64, Job)>,
    results: Receiver<Scored>,
    handle: Option<JoinHandle<()>>,

    /// 最近一次提交的序号；与 `Engine::sentence_done` 比判断还有没有在算。
    latest: Cell<u64>,
}

impl RescoreWorker {
    pub fn spawn(scorer: Box<dyn SentenceScorer>, wake: WakeSlot) -> Self {
        let (jobs, job_rx) = channel::<(u64, Job)>();
        let (result_tx, results) = channel::<Scored>();
        let handle = std::thread::Builder::new()
            .name("cloudime-rescore".to_owned())
            .spawn(move || {
                while let Ok((mut serial, mut job)) = job_rx.recv() {
                    // 攒了好几条只算最后一条
                    while let Ok((newer_serial, newer)) = job_rx.try_recv() {
                        serial = newer_serial;
                        job = newer;
                    }
                    let texts: Vec<&str> = job.texts.iter().map(String::as_str).collect();
                    let started = std::time::Instant::now();
                    let scores = scorer.score(&job.context, &texts);
                    tracing::debug!(
                        texts = texts.len(),
                        context_chars = job.context.chars().count(),
                        ms = started.elapsed().as_millis(),
                        "神经重打分完成"
                    );
                    let done = Scored {
                        serial,
                        context: job.context,
                        texts: job.texts,
                        scores,
                    };
                    if result_tx.send(done).is_err() {
                        break;
                    }
                    wake.ring();
                }
            })
            .ok();
        if handle.is_none() {
            tracing::warn!("起不了神经重打分线程，本次不用模型");
        }
        Self {
            jobs,
            results,
            handle,
            latest: Cell::new(0),
        }
    }

    pub fn is_alive(&self) -> bool {
        self.handle.is_some()
    }

    pub fn latest(&self) -> u64 {
        self.latest.get()
    }

    pub fn submit(&self, context: String, texts: Vec<String>) {
        let serial = self.latest.get() + 1;
        self.latest.set(serial);
        if self.jobs.send((serial, Job { context, texts })).is_err() {
            tracing::warn!("神经重打分线程已退出");
        }
    }

    /// 取一条打好的分；没有就 `None`。
    pub fn poll(&self) -> Option<Scored> {
        self.results.try_recv().ok()
    }
}

impl Drop for RescoreWorker {
    fn drop(&mut self) {
        // 关掉任务通道线程就会退出；不等它（模型可能正算到一半）
        let _ = self.handle.take();
    }
}
