use anyhow::{Context, Result};
use iroh::{
    EndpointId,
    endpoint::Connection,
    protocol::{AcceptError, ProtocolHandler},
};
use ndarray::{Array2, Array4};
use open_clip_inference::VisionEmbedder;
use ort::{
    ep::ExecutionProviderDispatch,
    session::{Session, builder::GraphOptimizationLevel},
    value::TensorRef,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokenizers::Tokenizer;
use tracing::{info, warn};

pub const AI_PROCESSING_ALPN: &[u8] = b"nectan/photo-embedder/1";
pub const MAX_RESPONSE_SIZE: usize = 1024 * 1024;
const MAX_PAYLOAD_SIZE: usize = 20 * 1024 * 1024;
const MAX_TEXT_TOKENS: usize = 64;
const MEAN: [f32; 3] = [0.5, 0.5, 0.5];
const STD: [f32; 3] = [0.5, 0.5, 0.5];

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
pub enum ModelId {
    Siglip2Base224,
    Siglip2Base256,
    Siglip2Large256,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum EmbedInput {
    Image(Vec<u8>),
    Text(String),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Embed {
        model: Option<ModelId>,
        input: EmbedInput,
    },
    ListModels,
    SetActiveModel(ModelId),
    Stats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: ModelId,
    pub name: String,
    pub dim: u16,
    pub input_size: u32,
    pub downloaded: bool,
    pub loaded: bool,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Face {
    pub bbox: [f32; 4],
    pub score: f32,
    pub landmarks: [[f32; 2]; 5],
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StatsSnapshot {
    pub uptime_secs: u64,
    pub image_embeds: u64,
    pub text_embeds: u64,
    pub face_requests: u64,
    pub errors: u64,
    pub bytes_in: u64,
    pub avg_latency_ms: f32,
    pub max_latency_ms: f32,
    pub active_model: ModelId,
    pub loaded_models: Vec<ModelId>,
    pub per_model: Vec<(ModelId, u64)>,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    Embedding {
        model: ModelId,
        dim: u16,
        vector: Vec<f32>,
    },
    Faces(Vec<Face>),
    Models(Vec<ModelInfo>),
    Active(ModelId),
    Stats(StatsSnapshot),
    Err(String),
}

struct ModelSpec {
    id: ModelId,
    name: &'static str,
    base_url: &'static str,
    dir: &'static str,
    input_size: u32,
    dim: u16,
    vision_file: &'static str,
    text_file: &'static str,
}

static MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: ModelId::Siglip2Base224,
        name: "SigLIP2 base 224",
        base_url: "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/main",
        dir: "models/siglip2-base-224",
        input_size: 224,
        dim: 768,
        vision_file: "onnx/vision_model_fp16.onnx",
        text_file: "onnx/text_model_fp16.onnx",
    },
    ModelSpec {
        id: ModelId::Siglip2Base256,
        name: "SigLIP2 base 256",
        base_url: "https://huggingface.co/onnx-community/siglip2-base-patch16-256-ONNX/resolve/main",
        dir: "models/siglip2-base-256",
        input_size: 256,
        dim: 768,
        vision_file: "onnx/vision_model_fp16.onnx",
        text_file: "onnx/text_model_fp16.onnx",
    },
    ModelSpec {
        id: ModelId::Siglip2Large256,
        name: "SigLIP2 large 256",
        base_url: "https://huggingface.co/onnx-community/siglip2-large-patch16-256-ONNX/resolve/main",
        dir: "models/siglip2-large-256",
        input_size: 256,
        dim: 1024,
        vision_file: "onnx/vision_model_fp16.onnx",
        text_file: "onnx/text_model_fp16.onnx",
    },
];

fn spec(id: ModelId) -> &'static ModelSpec {
    MODELS
        .iter()
        .find(|model| model.id == id)
        .expect("model missing from registry")
}

impl ModelSpec {
    fn files_present(&self) -> bool {
        let dir = Path::new(self.dir);
        dir.join("vision_model.onnx").exists()
            && dir.join("text_model.onnx").exists()
            && dir.join("tokenizer.json").exists()
    }
}

struct Siglip2Pipeline {
    spec: &'static ModelSpec,
    vision_model: Session,
    text_model: Session,
    tokenizer: Tokenizer,
}

fn l2_normalize(mut vector: Vec<f32>) -> Vec<f32> {
    let norm =
        vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > 1e-12 {
        for value in &mut vector {
            *value /= norm;
        }
    }
    vector
}

fn embed_image(
    pipeline: &mut Siglip2Pipeline,
    image: &image::DynamicImage,
) -> Result<Vec<f32>> {
    let size = pipeline.spec.input_size;
    if image.width() != size || image.height() != size {
        anyhow::bail!(
            "model {} expects {size}x{size} image, got {}x{}",
            pipeline.spec.name,
            image.width(),
            image.height()
        );
    }

    let rgb = image.to_rgb8();
    let mut pixels =
        Array4::<f32>::zeros((1, 3, size as usize, size as usize));
    for (x, y, pixel) in rgb.enumerate_pixels() {
        let [r, g, b] = pixel.0;
        let (x, y) = (x as usize, y as usize);
        pixels[[0, 0, y, x]] =
            ((f32::from(r) / 255.0) - MEAN[0]) / STD[0];
        pixels[[0, 1, y, x]] =
            ((f32::from(g) / 255.0) - MEAN[1]) / STD[1];
        pixels[[0, 2, y, x]] =
            ((f32::from(b) / 255.0) - MEAN[2]) / STD[2];
    }

    let outputs = pipeline.vision_model.run(
        ort::inputs!["pixel_values" => TensorRef::from_array_view(&pixels)?],
    )?;
    let (_, data) =
        outputs["pooler_output"].try_extract_tensor::<f32>()?;
    Ok(l2_normalize(data.to_vec()))
}

fn embed_text(
    pipeline: &mut Siglip2Pipeline,
    query: &str,
) -> Result<Vec<f32>> {
    let encoding = pipeline
        .tokenizer
        .encode(query.trim().to_lowercase(), true)
        .map_err(|error| {
            anyhow::anyhow!("tokenizer error: {error}")
        })?;
    let mut ids: Vec<i64> = encoding
        .get_ids()
        .iter()
        .take(MAX_TEXT_TOKENS)
        .map(|&id| i64::from(id))
        .collect();
    ids.resize(MAX_TEXT_TOKENS, 1);

    let input_ids =
        Array2::from_shape_vec((1, MAX_TEXT_TOKENS), ids)?;
    let outputs = pipeline.text_model.run(
        ort::inputs!["input_ids" => TensorRef::from_array_view(&input_ids)?],
    )?;
    let (_, data) =
        outputs["pooler_output"].try_extract_tensor::<f32>()?;
    Ok(l2_normalize(data.to_vec()))
}

fn download_file_if_missing(path: &Path, url: &str) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    info!("Downloading {}", path.display());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let temporary = path.with_extension("tmp");
    let mut response = ureq::get(url).call()?;
    let mut reader = response.body_mut().as_reader();
    let mut file = File::create(&temporary)?;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
    }
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, path)?;
    Ok(())
}

fn build_session(
    environment: &ort::environment::Environment,
    path: &Path,
) -> Result<Session> {
    Session::builder(environment)
        .map_err(|error| anyhow::anyhow!("{error}"))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|error| anyhow::anyhow!("{error}"))?
        .with_intra_threads(4)
        .map_err(|error| anyhow::anyhow!("{error}"))?
        .commit_from_file(path)
        .map_err(|error| anyhow::anyhow!("{error}"))
}

fn load_siglip2(spec: &'static ModelSpec) -> Result<Siglip2Pipeline> {
    let dir = Path::new(spec.dir);
    let files = [
        (
            "vision_model.onnx",
            format!("{}/{}", spec.base_url, spec.vision_file),
        ),
        (
            "text_model.onnx",
            format!("{}/{}", spec.base_url, spec.text_file),
        ),
        (
            "tokenizer.json",
            format!("{}/tokenizer.json", spec.base_url),
        ),
    ];
    for (local_name, url) in &files {
        download_file_if_missing(&dir.join(local_name), url)?;
    }

    info!("Loading {} ONNX sessions", spec.name);
    let environment =
        ort::init().with_name("nectan-ai-processing").build()?;
    let vision_model =
        build_session(&environment, &dir.join("vision_model.onnx"))?;
    let text_model =
        build_session(&environment, &dir.join("text_model.onnx"))?;
    let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json"))
        .map_err(|error| {
            anyhow::anyhow!("failed to load tokenizer: {error}")
        })?;

    Ok(Siglip2Pipeline {
        spec,
        vision_model,
        text_model,
        tokenizer,
    })
}

struct ModelManager {
    active: RwLock<ModelId>,
    loaded: tokio::sync::Mutex<
        HashMap<ModelId, Arc<Mutex<Siglip2Pipeline>>>,
    >,
    keep_loaded: usize,
}

impl ModelManager {
    fn new(initial: ModelId, keep_loaded: usize) -> Self {
        Self {
            active: RwLock::new(initial),
            loaded: Default::default(),
            keep_loaded,
        }
    }

    fn active(&self) -> ModelId {
        *self
            .active
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn get(
        &self,
        id: ModelId,
    ) -> Result<Arc<Mutex<Siglip2Pipeline>>> {
        let mut loaded = self.loaded.lock().await;
        if let Some(pipeline) = loaded.get(&id) {
            return Ok(pipeline.clone());
        }
        let pipeline = tokio::task::spawn_blocking(move || {
            load_siglip2(spec(id))
        })
        .await??;
        let pipeline = Arc::new(Mutex::new(pipeline));
        loaded.insert(id, pipeline.clone());
        Ok(pipeline)
    }

    async fn set_active(&self, id: ModelId) -> Result<()> {
        self.get(id).await?;
        *self
            .active
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = id;
        let mut loaded = self.loaded.lock().await;
        if loaded.len() > self.keep_loaded {
            loaded.retain(|loaded_id, _| *loaded_id == id);
        }
        Ok(())
    }

    async fn loaded_ids(&self) -> Vec<ModelId> {
        self.loaded.lock().await.keys().copied().collect()
    }

    async fn list(&self) -> Vec<ModelInfo> {
        let loaded = self.loaded.lock().await;
        let active = self.active();
        MODELS
            .iter()
            .map(|spec| ModelInfo {
                id: spec.id,
                name: spec.name.to_string(),
                dim: spec.dim,
                input_size: spec.input_size,
                downloaded: spec.files_present(),
                loaded: loaded.contains_key(&spec.id),
                active: spec.id == active,
            })
            .collect()
    }
}

struct Stats {
    started: Instant,
    image_embeds: AtomicU64,
    text_embeds: AtomicU64,
    errors: AtomicU64,
    bytes_in: AtomicU64,
    timed_requests: AtomicU64,
    latency_us_sum: AtomicU64,
    latency_us_max: AtomicU64,
    per_model: Mutex<HashMap<ModelId, u64>>,
}

impl Stats {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            image_embeds: AtomicU64::new(0),
            text_embeds: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            bytes_in: AtomicU64::new(0),
            timed_requests: AtomicU64::new(0),
            latency_us_sum: AtomicU64::new(0),
            latency_us_max: AtomicU64::new(0),
            per_model: Default::default(),
        }
    }

    fn record(&self, bytes: usize, took: Duration, ok: bool) {
        let micros = took.as_micros() as u64;
        self.bytes_in.fetch_add(bytes as u64, Relaxed);
        self.timed_requests.fetch_add(1, Relaxed);
        self.latency_us_sum.fetch_add(micros, Relaxed);
        self.latency_us_max.fetch_max(micros, Relaxed);
        if !ok {
            self.errors.fetch_add(1, Relaxed);
        }
    }
}

struct Inner {
    models: ModelManager,
    stats: Stats,
    admins: HashSet<EndpointId>,
}

#[derive(Clone)]
pub struct AiProcessingProtocol {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for AiProcessingProtocol {
    fn fmt(
        &self,
        formatter: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        formatter.debug_struct("AiProcessingProtocol").finish()
    }
}

impl AiProcessingProtocol {
    pub fn new() -> Result<Self> {
        let admins: HashSet<EndpointId> =
            std::env::var("NECTAN_ADMIN_IDS")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(|id| {
                    id.parse()
                        .context("invalid id in NECTAN_ADMIN_IDS")
                })
                .collect::<Result<_>>()?;
        if admins.is_empty() {
            info!(
                "NECTAN_ADMIN_IDS is empty; AI model switching is disabled"
            );
        }

        Ok(Self {
            inner: Arc::new(Inner {
                models: ModelManager::new(ModelId::Siglip2Base224, 1),
                stats: Stats::new(),
                admins,
            }),
        })
    }

    async fn snapshot(&self) -> StatsSnapshot {
        let stats = &self.inner.stats;
        let timed = stats.timed_requests.load(Relaxed).max(1);
        let mut per_model: Vec<_> = stats
            .per_model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(id, count)| (*id, *count))
            .collect();
        per_model.sort_by_key(|(_, count)| std::cmp::Reverse(*count));

        StatsSnapshot {
            uptime_secs: stats.started.elapsed().as_secs(),
            image_embeds: stats.image_embeds.load(Relaxed),
            text_embeds: stats.text_embeds.load(Relaxed),
            face_requests: 0,
            errors: stats.errors.load(Relaxed),
            bytes_in: stats.bytes_in.load(Relaxed),
            avg_latency_ms: stats.latency_us_sum.load(Relaxed) as f32
                / timed as f32
                / 1000.0,
            max_latency_ms: stats.latency_us_max.load(Relaxed) as f32
                / 1000.0,
            active_model: self.inner.models.active(),
            loaded_models: self.inner.models.loaded_ids().await,
            per_model,
        }
    }

    async fn dispatch(
        &self,
        is_admin: bool,
        request: Request,
    ) -> Result<Response> {
        match request {
            Request::Embed { model, input } => {
                let id = model
                    .unwrap_or_else(|| self.inner.models.active());
                let pipeline = self.inner.models.get(id).await?;
                match &input {
                    EmbedInput::Image(_) => {
                        self.inner
                            .stats
                            .image_embeds
                            .fetch_add(1, Relaxed);
                    }
                    EmbedInput::Text(_) => {
                        self.inner
                            .stats
                            .text_embeds
                            .fetch_add(1, Relaxed);
                    }
                }
                *self
                    .inner
                    .stats
                    .per_model
                    .lock()
                    .unwrap_or_else(
                        std::sync::PoisonError::into_inner,
                    )
                    .entry(id)
                    .or_default() += 1;

                let vector = tokio::task::spawn_blocking(
                    move || -> Result<Vec<f32>> {
                        let mut pipeline =
                            pipeline.lock().map_err(|_| {
                                anyhow::anyhow!(
                                    "AI pipeline mutex poisoned"
                                )
                            })?;
                        match input {
                            EmbedInput::Image(bytes) => {
                                let image =
                                    image::load_from_memory(&bytes)?;
                                embed_image(&mut pipeline, &image)
                            }
                            EmbedInput::Text(query) => {
                                embed_text(&mut pipeline, &query)
                            }
                        }
                    },
                )
                .await??;

                Ok(Response::Embedding {
                    model: id,
                    dim: vector.len() as u16,
                    vector,
                })
            }
            Request::ListModels => {
                Ok(Response::Models(self.inner.models.list().await))
            }
            Request::SetActiveModel(id) => {
                if !is_admin {
                    anyhow::bail!("forbidden: admin only");
                }
                self.inner.models.set_active(id).await?;
                Ok(Response::Active(id))
            }
            Request::Stats => {
                Ok(Response::Stats(self.snapshot().await))
            }
        }
    }

    async fn handle(
        &self,
        is_admin: bool,
        bytes: Vec<u8>,
    ) -> Response {
        let request = match postcard::from_bytes::<Request>(&bytes) {
            Ok(request) => request,
            Err(error) => {
                return Response::Err(format!(
                    "invalid request: {error}"
                ));
            }
        };
        let heavy = matches!(request, Request::Embed { .. });
        let started = Instant::now();
        let result = self.dispatch(is_admin, request).await;
        if heavy {
            self.inner.stats.record(
                bytes.len(),
                started.elapsed(),
                result.is_ok(),
            );
        }
        result.unwrap_or_else(|error| {
            Response::Err(format!("{error:#}"))
        })
    }
}

impl ProtocolHandler for AiProcessingProtocol {
    async fn accept(
        &self,
        connection: Connection,
    ) -> Result<(), AcceptError> {
        let is_admin =
            self.inner.admins.contains(&connection.remote_id());
        loop {
            let (mut send, mut recv) = connection.accept_bi().await?;
            let server = self.clone();
            tokio::spawn(async move {
                let response = match recv
                    .read_to_end(MAX_PAYLOAD_SIZE)
                    .await
                {
                    Ok(bytes) => server.handle(is_admin, bytes).await,
                    Err(error) => Response::Err(format!(
                        "read stream error: {error}"
                    )),
                };
                match postcard::to_allocvec(&response) {
                    Ok(encoded) => {
                        if let Err(error) =
                            send.write_all(&encoded).await
                        {
                            warn!(
                                "Failed to write AI response: {error}"
                            );
                            return;
                        }
                        if let Err(error) = send.finish() {
                            warn!(
                                "Failed to finish AI response: {error}"
                            );
                        }
                    }
                    Err(error) => {
                        warn!("Failed to encode AI response: {error}")
                    }
                }
            });
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum SearchModel {
    MobileClip2S2,
    MobileClip2S3,
    MobileClip2S4,
}

impl SearchModel {
    fn hf_id(self) -> &'static str {
        match self {
            Self::MobileClip2S2 => {
                "RuteNL/MobileCLIP2-S2-OpenCLIP-ONNX"
            }
            Self::MobileClip2S3 => {
                "RuteNL/MobileCLIP2-S3-OpenCLIP-ONNX"
            }
            Self::MobileClip2S4 => {
                "RuteNL/MobileCLIP2-S4-OpenCLIP-ONNX"
            }
        }
    }

    pub async fn load_vision_with(
        self,
        providers: &[ExecutionProviderDispatch],
    ) -> Result<VisionEmbedder> {
        Ok(VisionEmbedder::from_hf(self.hf_id())
            .with_execution_providers(providers)
            .build()
            .await?)
    }
}

pub fn execution_providers() -> Vec<ExecutionProviderDispatch> {
    #[allow(unused_mut)]
    let mut providers = Vec::new();
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    providers.push(ort::ep::CUDA::default().build());
    #[cfg(target_os = "windows")]
    providers.push(ort::ep::DirectML::default().build());
    #[cfg(target_os = "macos")]
    providers.push(ort::ep::CoreML::default().build());
    providers
}

type EpFactory = fn() -> Vec<ExecutionProviderDispatch>;

fn bench_configs() -> Vec<(&'static str, EpFactory)> {
    #[allow(unused_mut)]
    let mut configs: Vec<(&'static str, EpFactory)> = vec![
        ("CPU", || vec![]),
        ("default list", execution_providers),
    ];
    #[cfg(feature = "ai-openvino")]
    {
        use ort::ep::OpenVINO;
        configs.push(("OpenVINO CPU", || {
            vec![OpenVINO::default().with_device_type("CPU").build()]
        }));
        configs.push(("OpenVINO GPU", || {
            vec![OpenVINO::default().with_device_type("GPU").build()]
        }));
        configs.push(("OpenVINO NPU", || {
            vec![OpenVINO::default().with_device_type("NPU").build()]
        }));
    }
    configs
}

fn score(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub async fn benchmark(
    model: SearchModel,
    photos: &[PathBuf],
) -> Result<()> {
    let images: Vec<image::DynamicImage> = photos
        .iter()
        .filter_map(|path| image::open(path).ok())
        .collect();
    anyhow::ensure!(
        images.len() >= 3,
        "need at least 3 readable images"
    );
    let images = Arc::new(images);

    println!(
        "{:<14} {:>9} {:>11} {:>10}",
        "config", "load ms", "ms/image", "similarity"
    );
    let mut reference: Option<Vec<f32>> = None;

    for (name, make_providers) in bench_configs() {
        let started = Instant::now();
        let vision =
            match model.load_vision_with(&make_providers()).await {
                Ok(vision) => vision,
                Err(error) => {
                    println!("{name:<14} failed to load: {error}");
                    continue;
                }
            };
        let load_ms = started.elapsed().as_millis();

        let images = images.clone();
        let run = tokio::task::spawn_blocking(
            move || -> Result<(f64, Vec<f32>)> {
                let sample = vision.embed_image(&images[0])?.to_vec();
                vision.embed_image(&images[1])?;
                let started = Instant::now();
                for image in images.iter() {
                    vision.embed_image(image)?;
                }
                Ok((
                    started.elapsed().as_secs_f64() * 1000.0
                        / images.len() as f64,
                    sample,
                ))
            },
        )
        .await?;

        match run {
            Ok((milliseconds, sample)) => {
                let similarity = reference
                    .as_ref()
                    .map(|reference| score(reference, &sample))
                    .unwrap_or(1.0);
                if reference.is_none() {
                    reference = Some(sample);
                }
                println!(
                    "{name:<14} {load_ms:>9} {milliseconds:>11.1} {similarity:>10.4}"
                );
            }
            Err(error) => {
                println!("{name:<14} failed to run: {error}")
            }
        }
    }
    Ok(())
}
