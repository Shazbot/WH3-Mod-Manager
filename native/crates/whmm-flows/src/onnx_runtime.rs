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
use ort::value::{Outlet, Tensor, TensorElementType, ValueType};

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

/// One dimension of a tensor as `onnxruntime-node` reports it: a number when fixed, a string (the symbol, possibly empty)
/// when dynamic.
#[derive(Clone, Debug, PartialEq)]
pub enum Dim {
    Fixed(i64),
    Symbolic(String),
}

/// `session.inputMetadata[i]` / `outputMetadata[i]`.
#[derive(Clone, Debug)]
pub struct ValueMeta {
    pub name: String,
    pub is_tensor: bool,
    /// `float32`, `string`, `int64`, ...; empty for a value that is not a tensor.
    pub type_name: String,
    pub shape: Vec<Dim>,
}

fn element_name(ty: TensorElementType) -> &'static str {
    match ty {
        TensorElementType::Float32 => "float32",
        TensorElementType::Uint8 => "uint8",
        TensorElementType::Int8 => "int8",
        TensorElementType::Uint16 => "uint16",
        TensorElementType::Int16 => "int16",
        TensorElementType::Int32 => "int32",
        TensorElementType::Int64 => "int64",
        TensorElementType::String => "string",
        TensorElementType::Bool => "bool",
        TensorElementType::Float16 => "float16",
        TensorElementType::Float64 => "float64",
        TensorElementType::Uint32 => "uint32",
        TensorElementType::Uint64 => "uint64",
        TensorElementType::Bfloat16 => "bfloat16",
        _ => "undefined",
    }
}

fn meta_of(outlet: &Outlet) -> ValueMeta {
    match outlet.dtype() {
        ValueType::Tensor { ty, shape, dimension_symbols } => ValueMeta {
            name: outlet.name().to_string(),
            is_tensor: true,
            type_name: element_name(*ty).to_string(),
            shape: shape.iter().zip(dimension_symbols.iter()).map(|(dim, symbol)| {
                if *dim >= 0 { Dim::Fixed(*dim) } else { Dim::Symbolic(symbol.clone()) }
            }).collect(),
        },
        _ => ValueMeta { name: outlet.name().to_string(), is_tensor: false, type_name: String::new(), shape: Vec::new() },
    }
}

/// A tensor handed to a session: `[rows, width]` float32 or string data, row-major.
pub enum Feed {
    Float(Vec<i64>, Vec<f32>),
    Text(Vec<i64>, Vec<String>),
}

/// An output that is not float32 comes back as `None` (`asFloatData` refuses it).
pub type Output = Option<Vec<f32>>;

/// A model loaded for one call (`InferenceSession.create(bytes, options)`; dropped when the call ends).
pub struct OnnxModel {
    session: Session,
}

impl OnnxModel {
    pub fn create(dll_path: &str, model: &[u8], intra_op_threads: usize) -> Result<OnnxModel, String> {
        let environment = ensure_runtime(dll_path)?;
        Ok(OnnxModel { session: create_session(environment, model, intra_op_threads)? })
    }

    pub fn input_names(&self) -> Vec<String> {
        self.session.inputs().iter().map(|input| input.name().to_string()).collect()
    }

    pub fn output_names(&self) -> Vec<String> {
        self.session.outputs().iter().map(|output| output.name().to_string()).collect()
    }

    pub fn input_metadata(&self) -> Vec<ValueMeta> {
        self.session.inputs().iter().map(meta_of).collect()
    }

    pub fn output_metadata(&self) -> Vec<ValueMeta> {
        self.session.outputs().iter().map(meta_of).collect()
    }

    /// `session.run(feeds)`: every output, as float32 data when it is float32.
    pub fn run(&mut self, feeds: Vec<(String, Feed)>) -> Result<Vec<(String, Output)>, String> {
        let mut inputs: Vec<(String, ort::session::SessionInputValue<'static>)> = Vec::new();
        for (name, feed) in feeds {
            let value: ort::session::SessionInputValue<'static> = match feed {
                Feed::Float(shape, data) => Tensor::from_array((shape, data.into_boxed_slice())).map_err(|error| error.to_string())?.into(),
                Feed::Text(shape, data) => Tensor::from_string_array((shape, data.as_slice())).map_err(|error| error.to_string())?.into(),
            };
            inputs.push((name, value));
        }
        let names = self.output_names();
        let outputs = self.session.run(inputs).map_err(|error| error.to_string())?;
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let data = outputs[name.as_str()].try_extract_tensor::<f32>().ok().map(|(_, data)| data.to_vec());
            out.push((name, data));
        }
        Ok(out)
    }
}

/// What a probe run returns: the version and the output as raw `f32` bits.
pub struct ProbeResult {
    pub output_bits: Vec<u32>,
    pub output_shape: Vec<i64>,
}

/// Runs a one-input, one-output float32 model on `input` (shape `shape`): the coexistence and packaging probe.
pub fn probe(dll_path: &str, model: &[u8], shape: &[i64], input: &[f32], intra_op: Option<f64>) -> Result<ProbeResult, String> {
    let mut session = OnnxModel::create(dll_path, model, intra_op_threads(intra_op))?;
    let input_name = session.input_names().into_iter().next().ok_or("the model has no input")?;
    let output_name = session.output_names().into_iter().next().ok_or("the model has no output")?;
    let outputs = session.run(vec![(input_name, Feed::Float(shape.to_vec(), input.to_vec()))])?;
    let data = outputs.into_iter().find(|(name, _)| *name == output_name).and_then(|(_, data)| data).ok_or("the output is not float32")?;
    Ok(ProbeResult { output_bits: data.iter().map(|value| value.to_bits()).collect(), output_shape: vec![shape.first().copied().unwrap_or(1), data.len() as i64 / shape.first().copied().unwrap_or(1).max(1)] })
}
