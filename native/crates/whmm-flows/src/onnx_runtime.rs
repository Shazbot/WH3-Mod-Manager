//! ONNX Runtime for the ONNX node (S7-5), loaded at run time from the `onnxruntime.dll` that `onnxruntime-node` ships:
//! the adapter passes its absolute path, the process loads that one file, and `onnxruntime-node` (the `WHMM_NATIVE=off`
//! fallback and the TypeScript tests) keeps working beside it in the same process.
//!
//! Session options are those of `onnxInference.ts`: CPU execution provider only, `intraOpNumThreads` clamped to 1..=8,
//! `interOpNumThreads` 1, graph optimization "all", a session created per call from the model bytes.
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;

/// The environment ONNX Runtime was initialised with (and the path it was loaded from), or why it could not be.
static RUNTIME: OnceLock<Result<(String, Environment), String>> = OnceLock::new();

/// Loads ONNX Runtime from `dll_path` (once per process; a later call must name the same file).
pub fn ensure_runtime(dll_path: &str) -> Result<&'static Environment, String> {
    let loaded = RUNTIME.get_or_init(|| {
        let builder = ort::init_from(dll_path).map_err(|error| error.to_string())?;
        let environment = builder.with_name("whmm").build().map_err(|error| error.to_string())?;
        Ok((dll_path.to_string(), environment))
    });
    match loaded {
        Ok((first, environment)) if first.eq_ignore_ascii_case(dll_path) => Ok(environment),
        Ok((first, _)) => Err(format!("ONNX Runtime was already loaded from {first}, not {dll_path}")),
        Err(message) => Err(message.clone()),
    }
}

/// `clamp(floor(threads ?? 1), 1, 8)`.
pub fn intra_op_threads(requested: Option<f64>) -> usize {
    let value = requested.unwrap_or(1.0);
    if value.is_nan() {
        return 1;
    }
    value.floor().clamp(1.0, 8.0) as usize
}

/// A session with the options of `onnxInference.ts`.
pub fn create_session(environment: &Environment, model: &[u8], intra_op_threads: usize) -> Result<Session, String> {
    let to_text = |error: ort::Error<_>| error.to_string();
    let builder = Session::builder(environment).map_err(|error| error.to_string())?;
    let builder = builder.with_optimization_level(GraphOptimizationLevel::All).map_err(to_text)?;
    let builder = builder.with_intra_threads(intra_op_threads).map_err(to_text)?;
    let mut builder = builder.with_inter_threads(1).map_err(to_text)?;
    builder.commit_from_memory(model).map_err(|error| error.to_string())
}

/// What a probe run returns: the version and the output as raw `f32` bits.
pub struct ProbeResult {
    pub output_bits: Vec<u32>,
    pub output_shape: Vec<i64>,
}

/// Runs a one-input, one-output float32 model on `input` (shape `shape`): the coexistence and packaging probe.
pub fn probe(dll_path: &str, model: &[u8], shape: &[i64], input: &[f32], intra_op: Option<f64>) -> Result<ProbeResult, String> {
    let environment = ensure_runtime(dll_path)?;
    let mut session = create_session(environment, model, intra_op_threads(intra_op))?;
    let input_name = session.inputs().first().map(|input| input.name().to_string()).ok_or("the model has no input")?;
    let output_name = session.outputs().first().map(|output| output.name().to_string()).ok_or("the model has no output")?;
    let tensor = Tensor::from_array((shape.to_vec(), input.to_vec().into_boxed_slice())).map_err(|error| error.to_string())?;
    let outputs = session.run(ort::inputs![input_name.as_str() => tensor]).map_err(|error| error.to_string())?;
    let (output_shape, data) = outputs[output_name.as_str()].try_extract_tensor::<f32>().map_err(|error| error.to_string())?;
    Ok(ProbeResult { output_bits: data.iter().map(|value| value.to_bits()).collect(), output_shape: output_shape.iter().copied().collect() })
}
