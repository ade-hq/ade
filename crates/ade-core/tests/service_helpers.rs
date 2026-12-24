use std::{
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};

use ade_core::supervisor::{Options, StartError, run};
use ade_platform::{CoreLifetime, IpcStream, Platform};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};

const IO_BOUND: Duration = Duration::from_secs(5);

pub fn hello() -> Value {
    json!({
        "t": "hello",
        "protocol": {"versions": [1]},
        "client": {"name": "service-test", "version": "1"},
        "features": []
    })
}

pub struct Core {
    pub client: Platform,
    pub runtime: Runtime,
    started: std::time::Instant,
    task: Option<JoinHandle<Result<(), StartError>>>,
}

impl Core {
    pub fn start(platform: Platform, client: Platform) -> Self {
        Self::start_with(platform, client, |platform| {
            run(platform, Options::default())
        })
    }

    pub fn start_with(
        platform: Platform,
        client: Platform,
        run: impl FnOnce(Platform) -> Result<(), StartError> + Send + 'static,
    ) -> Self {
        let started = std::time::Instant::now();
        let task = thread::Builder::new()
            .name("service-test-core".into())
            .spawn(move || run(platform))
            .unwrap();
        Self {
            client,
            runtime: Builder::new_current_thread().enable_all().build().unwrap(),
            started,
            task: Some(task),
        }
    }

    pub fn connect(&self) -> Box<dyn IpcStream> {
        self.runtime
            .block_on(self.client.ipc.connect(IO_BOUND))
            .expect("platform IPC connected")
            .stream
    }

    pub fn write(&self, stream: &mut dyn IpcStream, message: &Value) {
        self.runtime
            .block_on(timeout_on(IO_BOUND, write_frame(stream, message)));
    }

    pub fn read(&self, stream: &mut dyn IpcStream) -> Value {
        self.read_with_timeout(stream, IO_BOUND)
    }

    pub fn read_with_timeout(&self, stream: &mut dyn IpcStream, bound: Duration) -> Value {
        serde_json::from_slice(&self.read_bytes(stream, bound)).unwrap()
    }

    pub fn read_bytes(&self, stream: &mut dyn IpcStream, bound: Duration) -> Vec<u8> {
        self.runtime.block_on(timeout_on(bound, read_frame(stream)))
    }

    pub fn greet(&self, stream: &mut dyn IpcStream) -> Value {
        self.write(stream, &hello());
        let frame = self.read(stream);
        assert_eq!(frame["t"], "welcome", "{frame}");
        frame
    }

    pub fn request(&self, stream: &mut dyn IpcStream, id: u32, op: &str, args: Value) -> Value {
        self.write(
            stream,
            &json!({"t": "req", "id": id, "op": op, "args": args}),
        );
        let response = self.read(stream);
        assert_eq!(response["id"], id, "{response}");
        response
    }

    pub fn wait_initialized(&self, stream: &mut dyn IpcStream) -> Value {
        let deadline = std::time::Instant::now() + IO_BOUND;
        loop {
            let response = self.request(stream, 1, "core.status", json!({}));
            match response["result"]["core"]["state"].as_str() {
                Some("ready" | "degraded") => {
                    probe_says(&format!("suite {}", self.started.elapsed().as_millis()));
                    return response;
                }
                Some("starting") if std::time::Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10))
                }
                _ => panic!("service did not finish initialization: {response}"),
            }
        }
    }

    pub fn stop(&mut self, stream: &mut dyn IpcStream) -> Value {
        let lifetime = self.client.lifetime.clone();
        let stopping = thread::spawn(move || request_stop(lifetime));
        let bye = self.read(stream);
        let end = stopping.join().unwrap();
        assert!(end, "platform completed the stop");
        self.task.take().unwrap().join().unwrap().unwrap();
        bye
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            if !task.is_finished() {
                let _ = request_stop(self.client.lifetime.clone());
            }
            if task.is_finished() {
                let _ = task.join();
            }
        }
    }
}

fn request_stop(lifetime: Arc<dyn CoreLifetime>) -> bool {
    lifetime.stop(IO_BOUND).is_ok()
}

async fn timeout_on<T>(bound: Duration, operation: impl Future<Output = std::io::Result<T>>) -> T {
    timeout(bound, operation)
        .await
        .expect("bounded local I/O")
        .expect("local I/O")
}

async fn write_frame(stream: &mut dyn IpcStream, message: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(message).unwrap();
    stream
        .write_u32((body.len() + 1).try_into().unwrap())
        .await?;
    stream.write_u8(0).await?;
    stream.write_all(&body).await
}

async fn read_frame(stream: &mut dyn IpcStream) -> std::io::Result<Vec<u8>> {
    let length = stream.read_u32().await?;
    assert!((1..=4_194_305).contains(&length));
    assert_eq!(stream.read_u8().await?, 0);
    let mut body = vec![0; length as usize - 1];
    stream.read_exact(&mut body).await?;
    Ok(body)
}

/// Probe (ADE-734), never merged: past the capture of a passing test.
fn probe_says(line: &str) {
    use std::io::Write;
    let exe = std::env::current_exe().unwrap();
    let exe = exe.file_name().unwrap().to_string_lossy().into_owned();
    let name = thread::current().name().unwrap_or("?").to_owned();
    let line = format!("\nPROBE734 {line} {exe} {name}\n");
    let _ = std::io::stderr().write_all(line.as_bytes());
}

#[derive(Default)]
struct ProbeSink(std::sync::Mutex<Vec<(Duration, &'static str)>>);

impl ade_platform::TraceSink for ProbeSink {
    fn event(&self, event: &ade_platform::TraceEvent) {
        if let ade_platform::Stage::Core(stage) = event.stage {
            self.0.lock().unwrap().push((event.at, stage));
        }
    }
}

fn probe_open(directory: &std::path::Path) {
    let root = tempfile::tempdir_in(directory).unwrap();
    let root = root.path().canonicalize().unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let sink = Arc::new(ProbeSink::default());
    let mut config = ade_platform::fake::FakeConfig::new(&root);
    config.trace_sinks.push(sink.clone());
    let (platform, machine) = ade_platform::fake::platform(config).unwrap();
    // The two names mark the time in the trace of the system calls.
    let _ = std::fs::File::open(root.join("PROBE-START"));
    let mut core = Core::start(platform, machine.another_instance());
    let mut stream = core.connect();
    core.greet(&mut *stream);
    let begun = std::time::Instant::now();
    let mut opening = Duration::ZERO;
    loop {
        let response = core.request(&mut *stream, 1, "core.status", json!({}));
        if response["result"]["core"]["state"] != "starting" {
            break;
        }
        if response["result"]["store"]["state"] == "opening" {
            opening = begun.elapsed();
        }
        assert!(begun.elapsed() < Duration::from_secs(30), "{response}");
        thread::sleep(Duration::from_millis(1));
    }
    let _ = std::fs::File::open(root.join("PROBE-READY"));
    let ready = core.started.elapsed();
    let _ = core.stop(&mut *stream);
    thread::sleep(Duration::from_millis(20));
    let stages = sink.0.lock().unwrap();
    let at = |name| {
        stages
            .iter()
            .find(|(_, stage)| *stage == name)
            .map(|one| one.0)
    };
    let store = at("core.ready")
        .zip(at("store.open"))
        .map(|(to, from)| to - from);
    probe_says(&format!(
        "open ready_us={} store_us={} seen_opening_us={}",
        ready.as_micros(),
        store.map_or(-1, |store| store.as_micros() as i64),
        opening.as_micros(),
    ));
}

#[test]
fn probe_worker() {
    let Some(directory) = std::env::var_os("ADE_PROBE_DIR") else {
        return;
    };
    let rounds: usize = std::env::var("ADE_PROBE_ROUNDS").unwrap().parse().unwrap();
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let directory = std::path::PathBuf::from(directory.clone());
            thread::spawn(move || {
                for _ in 0..rounds {
                    let directory = directory.clone();
                    if std::panic::catch_unwind(move || probe_open(&directory)).is_err() {
                        probe_says("open panicked");
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
}

#[test]
fn probe_store_open() {
    let exe = std::env::current_exe().unwrap();
    let name = exe.file_name().unwrap().to_string_lossy().into_owned();
    if !name.starts_with("logging-") || std::env::var_os("ADE_PROBE_DIR").is_some() {
        return;
    }
    // The other cases of this binary end first.
    thread::sleep(Duration::from_secs(5));
    let output = std::process::Command::new("bash")
        .args(["-c", PROBE])
        .env("EXE", &exe)
        .output()
        .unwrap();
    for text in [output.stdout, output.stderr] {
        for line in String::from_utf8_lossy(&text).lines() {
            if !line.trim().is_empty() {
                probe_says(&format!("| {line} |"));
            }
        }
    }
}

const PROBE: &str = r##"
set -u
export ADE_PROBE_ROUNDS
sudo apt-get install -y strace eatmydata dmsetup >/tmp/probe-apt.txt 2>&1 || tail -5 /tmp/probe-apt.txt
work=$(mktemp -d /tmp/probe734.XXXX)
findmnt -no SOURCE,FSTYPE,OPTIONS -T /tmp; findmnt -no SOURCE,FSTYPE,OPTIONS /dev/shm; nproc
run() { "$EXE" --exact service_helpers::probe_worker --nocapture; }
cat > "$work/sum.py" <<'PY'
import glob,re,sys
kind=sys.argv[1]; prefix=sys.argv[2]
if kind=="open":
    v=[]
    text=open(prefix,errors="replace").read()
    for m in re.finditer(r"ready_us=(\d+) store_us=(-?\d+) seen_opening_us=(\d+)",text): v.append(tuple(map(int,m.groups())))
    print("opens",len(v),"panicked",text.count("open panicked"))
    for i,n in enumerate(["ready","store.open to core.ready","seen opening"]):
        x=sorted(one[i]/1000 for one in v)
        if x: print(f"{n}: min {x[0]:.1f} median {x[len(x)//2]:.1f} p90 {x[int(len(x)*.9)]:.1f} max {x[-1]:.1f} ms")
    for line in text.splitlines():
        if "panicked at" in line or "did not finish" in line or "bounded" in line: print(line[:300])
    sys.exit()
calls=[]; start={}; ready={}
for f in glob.glob(prefix+".*"):
    for line in open(f,errors="replace"):
        m=re.match(r"(\d+\.\d+) (\w+)\((.*)\)\s+= .*<(\d+\.\d+)>$",line.strip())
        if not m: continue
        ts,name,args,dur=float(m[1]),m[2],m[3],float(m[4])
        r=re.search(r"/(\.tmp\w+)/?(.*?)[>\"]",args)
        root=r[1] if r else None
        if "PROBE-START" in args: start[root]=ts
        elif "PROBE-READY" in args: ready[root]=ts
        else: calls.append((ts,name,root,r[2] if r else args[:80],dur))
if kind=="calls":
    n=len(ready); by={}; total=0; flush=0; count=0
    for ts,name,root,path,dur in calls:
        if root in ready and start[root]<=ts<=ready[root]:
            key=(name,re.sub(r"[0-9a-fA-F-]{8,}|\d+","N",path.split("/")[-1]))
            c=by.setdefault(key,[0,0.0]); c[0]+=1; c[1]+=dur; total+=dur
            if name in("fsync","fdatasync"): flush+=dur; count+=1
    span=sum(ready[k]-start[k] for k in ready)
    if n:
        print(f"opens {n}; per open: start to ready {span/n*1000:.1f} ms, flushes {count/n:.1f} taking {flush/n*1000:.1f} ms, all traced file calls {total/n*1000:.1f} ms")
    for key,c in sorted(by.items(),key=lambda one:-one[1][1])[:16]: print(key[0],key[1],f"{c[0]/n:.2f} calls {c[1]/n*1000:.2f} ms per open")
else:
    for ts,name,root,path,dur in sorted(calls):
        if dur>=1: print(f"{name} {path} {dur:.2f} s, before ready: {root in start and ts>=start[root] and (root not in ready or ts<=ready[root])}")
PY
calls=trace=fsync,fdatasync,sync_file_range,openat,write,pwrite64,ftruncate,fallocate,rename,renameat,renameat2,unlink,unlinkat,mkdir,mkdirat,linkat,chmod,fchmod,fcntl,flock,close
measure() { run >"$work/$1.txt" 2>&1; echo "== $1"; python3 "$work/sum.py" open "$work/$1.txt"; }
export ADE_PROBE_DIR="$work"; ADE_PROBE_ROUNDS=25
measure disk
export ADE_PROBE_DIR=/dev/shm; measure tmpfs
export ADE_PROBE_DIR="$work"
LD_PRELOAD=libeatmydata.so measure disk-without-flushes
ADE_PROBE_ROUNDS=6
strace -ff -ttt -T -y -e $calls -o "$work/trace" "$EXE" --exact service_helpers::probe_worker --nocapture >"$work/strace.txt" 2>&1
echo "== disk, traced"; python3 "$work/sum.py" calls "$work/trace"
# A disk that takes no write for eight seconds, under a file system of its own.
truncate -s 1G /dev/shm/probe734.img
loop=$(sudo losetup -f --show /dev/shm/probe734.img)
sudo dmsetup create probe734 --table "0 $(sudo blockdev --getsz "$loop") linear $loop 0"
sudo mkfs.ext4 -q /dev/mapper/probe734
mkdir -p "$work/slow"; sudo mount /dev/mapper/probe734 "$work/slow"; sudo chown "$(id -u)" "$work/slow"
export ADE_PROBE_DIR="$work/slow"
ADE_PROBE_ROUNDS=10; measure own-disk
stall() {
  echo "== $1: the disk takes nothing for 8 s"
  ( sleep 0.4; sudo dmsetup suspend --noflush --nolockfs probe734; sleep 8; sudo dmsetup resume probe734 ) &
  shift; "$@" >"$work/stall.txt" 2>&1
  wait
  python3 "$work/sum.py" open "$work/stall.txt"
}
ADE_PROBE_ROUNDS=40
stall stalled strace -ff -ttt -T -y -e $calls -o "$work/slowtrace" "$EXE" --exact service_helpers::probe_worker --nocapture
python3 "$work/sum.py" long "$work/slowtrace"
stall stalled-without-flushes env LD_PRELOAD=libeatmydata.so "$EXE" --exact service_helpers::probe_worker --nocapture
"##;
