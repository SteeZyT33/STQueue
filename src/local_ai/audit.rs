//! Local evidence receipts. Store only approved inputs and validated outputs.
use super::{inference::Stop, *};
use rusqlite::{params, Connection};
use std::time::Instant;

const RETENTION: i64 = 14 * 86400;
pub(super) fn prepare(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS reviews(
        id INTEGER PRIMARY KEY AUTOINCREMENT,repo TEXT NOT NULL,job INTEGER NOT NULL,
        run INTEGER NOT NULL,attempt INTEGER NOT NULL,quick INTEGER,created INTEGER NOT NULL,
        state TEXT NOT NULL,body TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS review_job ON reviews(repo,job,run,attempt);
        CREATE INDEX IF NOT EXISTS review_reuse ON reviews(repo,quick);
        UPDATE reviews SET state='interrupted' WHERE state='running';",
    )?;
    db.execute("DELETE FROM reviews WHERE created<?", [now() - RETENTION])?;
    Ok(())
}

pub(super) fn history(path: &Path, key: &Key, quick: u64) -> rusqlite::Result<Vec<Value>> {
    let db = Connection::open(path)?;
    let mut s = db.prepare(
        "SELECT id,state,body,job=?2 AND run=?3 AND attempt=?4 FROM reviews
        WHERE repo=?1 AND ((job=?2 AND run=?3 AND attempt=?4) OR (quick=?5 AND state='complete'))
        AND created>=?6 ORDER BY id DESC LIMIT 12",
    )?;
    let rows = s.query_map(
        params![
            key.repo,
            key.id,
            key.run_id,
            key.attempt,
            quick as i64,
            now() - RETENTION
        ],
        |r| {
            let mut record: Value =
                serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default();
            record["id"] = json!(r.get::<_, i64>(0)?);
            record["state"] = json!(r.get::<_, String>(1)?);
            record["reused"] = json!(!r.get::<_, bool>(3)?);
            Ok(record)
        },
    )?;
    rows.collect()
}

pub(super) struct Log {
    db: Connection,
    id: i64,
    start: Instant,
    body: Value,
    min_free: u64,
    max_cpu: u64,
    min_vram: Option<u32>,
    max_temp: Option<u32>,
}

impl Log {
    pub(super) fn start(
        path: &Path,
        task: &Task,
        config: &Config,
        gate: &Gate,
    ) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        let k = &task.key;
        let deep = task.large();
        let model = if deep {
            config.deep.as_ref()
        } else {
            Some(&config.quick)
        };
        let t = now();
        let quick = (!task.deep).then_some(task.hash as i64);
        let body = json!({
            "started":t,"elapsed_ms":0,"events":[],"mode":task.label(),
            "approved":task.pi,"from_phone":task.from_phone,
            "model":model.and_then(|p|p.file_name()).and_then(|s|s.to_str()),
            "origin_job":k.id,
            "idle":gate.idle,"free_mib":gate.free,"cpu_pct":gate.cpu
        });
        db.execute("INSERT INTO reviews(repo,job,run,attempt,quick,created,state,body) VALUES (?,?,?,?,?,?,'running',?)",
            params![k.repo,k.id,k.run_id,k.attempt,quick,t,body.to_string()])?;
        let id = db.last_insert_rowid();
        db.execute(
            "DELETE FROM reviews WHERE created<? OR id<=?",
            params![t - RETENTION, id - 2000],
        )?;
        Ok(Self {
            db,
            id,
            start: Instant::now(),
            body,
            min_free: gate.free,
            max_cpu: gate.cpu,
            min_vram: None,
            max_temp: None,
        })
    }
    pub(super) fn host(&mut self, gate: &Gate) {
        self.min_free = self.min_free.min(gate.free);
        self.max_cpu = self.max_cpu.max(gate.cpu);
    }
    pub(super) fn gpu(&mut self, (free, temp): (u32, u32)) {
        self.min_vram = Some(self.min_vram.unwrap_or(free).min(free));
        self.max_temp = Some(self.max_temp.unwrap_or(temp).max(temp));
    }
    pub(super) fn event(&mut self, name: &str, data: Value) -> Result<(), Stop> {
        self.body["events"].as_array_mut().unwrap().push(json!({
            "at":self.start.elapsed().as_millis(),"name":name,"data":data
        }));
        self.write("running")
    }
    fn write(&mut self, state: &str) -> Result<(), Stop> {
        self.body["elapsed_ms"] = json!(self.start.elapsed().as_millis());
        self.body["samples"] = json!({"min_ram":self.min_free,"peak_cpu":self.max_cpu,"min_vram":self.min_vram,"max_gpu_temp":self.max_temp});
        match self.db.execute(
            "UPDATE reviews SET state=?,body=? WHERE id=?",
            params![state, self.body.to_string(), self.id],
        ) {
            Ok(1) => Ok(()),
            _ => Err(Stop::Failed("Local review history unavailable")),
        }
    }
    pub(super) fn finish(&mut self, result: &Result<Answer, Stop>) -> Result<(), Stop> {
        let state = match result {
            Ok(a) => {
                self.body["answer"] = json!(a);
                "complete"
            }
            Err(Stop::Interrupted(s)) => {
                self.body["reason"] = json!(s);
                "interrupted"
            }
            Err(Stop::Busy(s)) => {
                self.body["reason"] = json!(s);
                "deferred"
            }
            Err(Stop::Failed(s)) => {
                self.body["reason"] = json!(s);
                "failed"
            }
        };
        self.write(state)
    }
}
