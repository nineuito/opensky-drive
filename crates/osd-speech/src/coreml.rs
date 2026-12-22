//! A small safe layer over Core ML: load a compiled model, fill tensors, run it, read tensors.

use crate::SpeechError;
use block2::StackBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_core_ml::{
    MLComputeUnits, MLDictionaryFeatureProvider, MLFeatureProvider, MLFeatureValue, MLModel,
    MLModelConfiguration, MLMultiArray, MLMultiArrayDataType,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::NonNull;

/// Where a model may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Units {
    /// The processor only: quickest for a tiny model, which spends longer travelling to
    /// another unit than computing.
    Cpu,
    /// The Neural Engine, with the processor for what it cannot run. It leaves the graphics
    /// cores to the other apps.
    NeuralEngine,
}

/// A loaded model.
pub struct Model {
    model: Retained<MLModel>,
    name: String,
}

impl Model {
    /// Loads the compiled model (`.mlmodelc`) at `path`. The first load on a Mac also
    /// prepares it for the Neural Engine, which can take a minute; macOS keeps the result.
    ///
    /// # Errors
    /// Returns an error when the model is missing or Core ML refuses it.
    pub fn load(path: &Path, units: Units) -> Result<Self, SpeechError> {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if !path.is_dir() {
            return Err(SpeechError::ModelMissing(path.to_owned()));
        }
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        // SAFETY: plain setters on a configuration object this function owns, and a load from
        // a file address that outlives the call.
        let model = unsafe {
            let configuration = MLModelConfiguration::new();
            configuration.setComputeUnits(match units {
                Units::Cpu => MLComputeUnits::CPUOnly,
                Units::NeuralEngine => MLComputeUnits::CPUAndNeuralEngine,
            });
            MLModel::modelWithContentsOfURL_configuration_error(&url, &configuration)
        }
        .map_err(|error| model_error(&name, &error))?;
        Ok(Self { model, name })
    }

    /// Runs the model on `inputs` and waits for the result.
    ///
    /// # Errors
    /// Returns an error when an input does not fit the model or the run fails.
    pub fn run(&self, inputs: &Inputs) -> Result<Outputs, SpeechError> {
        // SAFETY: the provider holds only tensors, which is what the model expects; Core ML
        // checks their names and shapes and reports a mismatch as an error.
        let provider = unsafe { self.model.predictionFromFeatures_error(&inputs.provider) }
            .map_err(|error| model_error(&self.name, &error))?;
        Ok(Outputs { provider, name: self.name.clone() })
    }
}

/// The named tensors of one run. The tensors are shared, not copied, so the same inputs can
/// be refilled and run again.
pub struct Inputs {
    provider: Retained<ProtocolObject<dyn MLFeatureProvider>>,
}

impl Inputs {
    /// Names the tensors as the model does.
    ///
    /// # Errors
    /// Returns an error when Core ML refuses them.
    pub fn new(tensors: &[(&str, &Tensor)]) -> Result<Self, SpeechError> {
        let names: Vec<Retained<NSString>> =
            tensors.iter().map(|(name, _)| NSString::from_str(name)).collect();
        let values: Vec<Retained<AnyObject>> = tensors
            .iter()
            .map(|(_, tensor)| {
                // SAFETY: wraps a valid array.
                let value = unsafe { MLFeatureValue::featureValueWithMultiArray(&tensor.array) };
                value.into_super().into_super()
            })
            .collect();
        let keys: Vec<&NSString> = names.iter().map(|name| &**name).collect();
        let dictionary = NSDictionary::from_retained_objects(&keys, &values);
        // SAFETY: every value is an `MLFeatureValue`, as the initialiser requires.
        let provider = unsafe {
            MLDictionaryFeatureProvider::initWithDictionary_error(
                MLDictionaryFeatureProvider::alloc(),
                &dictionary,
            )
        }
        .map_err(|error| model_error("inputs", &error))?;
        Ok(Self { provider: ProtocolObject::from_retained(provider) })
    }
}

/// What a run produced.
pub struct Outputs {
    provider: Retained<ProtocolObject<dyn MLFeatureProvider>>,
    name: String,
}

impl Outputs {
    /// The tensor called `name`.
    ///
    /// # Errors
    /// Returns an error when the model has no such output.
    pub fn tensor(&self, name: &str) -> Result<Tensor, SpeechError> {
        // SAFETY: reads from a provider Core ML returned.
        let array = unsafe {
            self.provider
                .featureValueForName(&NSString::from_str(name))
                .and_then(|value| value.multiArrayValue())
        };
        array.map(|array| Tensor { array }).ok_or_else(|| SpeechError::Model {
            model: self.name.clone(),
            reason: format!("it gave no output called {name}"),
        })
    }
}

/// An array of numbers a model reads or writes.
pub struct Tensor {
    array: Retained<MLMultiArray>,
}

impl Tensor {
    /// A tensor of zeros for 32-bit floats.
    ///
    /// # Errors
    /// Returns an error when the memory cannot be had.
    pub fn floats(shape: &[usize]) -> Result<Self, SpeechError> {
        let mut tensor = Self::new(shape, MLMultiArrayDataType::Float32)?;
        tensor.fill(&[]);
        Ok(tensor)
    }

    /// A tensor holding one 32-bit integer, in `dimensions` dimensions of length one.
    ///
    /// # Errors
    /// Returns an error when the memory cannot be had.
    pub fn integer(dimensions: usize, value: i32) -> Result<Self, SpeechError> {
        let mut tensor = Self::new(&vec![1; dimensions], MLMultiArrayDataType::Int32)?;
        tensor.set_integer(value);
        Ok(tensor)
    }

    /// A tensor of zeros for 32-bit integers.
    ///
    /// # Errors
    /// Returns an error when the memory cannot be had.
    pub fn integers(shape: &[usize]) -> Result<Self, SpeechError> {
        let mut tensor = Self::new(shape, MLMultiArrayDataType::Int32)?;
        tensor.fill_integers(&[]);
        Ok(tensor)
    }

    fn new(shape: &[usize], kind: MLMultiArrayDataType) -> Result<Self, SpeechError> {
        let shape: Vec<Retained<NSNumber>> = shape.iter().map(|size| NSNumber::new_usize(*size)).collect();
        // SAFETY: the shape is a list of positive numbers.
        let array = unsafe {
            MLMultiArray::initWithShape_dataType_error(
                MLMultiArray::alloc(),
                &NSArray::from_retained_slice(&shape),
                kind,
            )
        }
        .map_err(|error| model_error("tensor", &error))?;
        Ok(Self { array })
    }

    /// Writes `values` from the start and zeros after them. Values beyond the tensor's size
    /// are ignored.
    pub fn fill(&mut self, values: &[f32]) {
        self.write(|target| fill(target, values));
    }

    /// As [`Self::fill`], for a tensor of integers.
    pub fn fill_integers(&mut self, values: &[i32]) {
        self.write(|target| fill(target, values));
    }

    /// Replaces the integer of a tensor made by [`Self::integer`].
    pub fn set_integer(&mut self, value: i32) {
        self.write(|target: &mut [i32]| target.fill(value));
    }

    /// The first number of a model's integer output.
    pub fn first_integer(&self) -> i32 {
        self.read(|values: &[i32]| values.first().copied()).unwrap_or(0)
    }

    /// The first number of a model's float output.
    pub fn first_float(&self) -> f32 {
        self.read(|values: &[f32]| values.first().copied()).unwrap_or(0.0)
    }

    /// The floats in index order, whatever gaps the model left between rows in memory.
    pub fn to_floats(&self) -> Vec<f32> {
        // SAFETY: plain reads of the array's description.
        let (shape, strides) = unsafe { (sizes(&self.array.shape()), sizes(&self.array.strides())) };
        self.read(|values: &[f32]| in_index_order(values, &shape, &strides))
    }

    /// Hands the memory to `read` as numbers of type `T`, which must be the tensor's own.
    fn read<T, R: Default>(&self, read: impl FnOnce(&[T]) -> R) -> R {
        let read = RefCell::new(Some(read));
        let result = RefCell::new(R::default());
        let handler = StackBlock::new(|bytes: NonNull<c_void>, size: isize| {
            let count = usize::try_from(size).unwrap_or(0) / size_of::<T>();
            // SAFETY: Core ML passes `size` readable bytes that stay valid for this call, and
            // the callers name the tensor's own number type.
            let values = unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast::<T>(), count) };
            if let Some(read) = read.borrow_mut().take() {
                *result.borrow_mut() = read(values);
            }
        });
        // SAFETY: the handler is called once, before this returns.
        unsafe { self.array.getBytesWithHandler(&handler) };
        result.take()
    }

    /// Hands the memory to `write` as numbers of type `T`, which must be the tensor's own.
    /// Only for tensors made here, whose rows have no gaps between them.
    fn write<T>(&mut self, write: impl FnOnce(&mut [T])) {
        let write = RefCell::new(Some(write));
        let handler =
            StackBlock::new(|bytes: NonNull<c_void>, size: isize, _: NonNull<NSArray<NSNumber>>| {
                let count = usize::try_from(size).unwrap_or(0) / size_of::<T>();
                // SAFETY: as in `read`, and `&mut self` makes this the only access.
                let values = unsafe { std::slice::from_raw_parts_mut(bytes.as_ptr().cast::<T>(), count) };
                if let Some(write) = write.borrow_mut().take() {
                    write(values);
                }
            });
        // SAFETY: the handler is called once, before this returns.
        unsafe { self.array.getMutableBytesWithHandler(&handler) };
    }
}

fn fill<T: Copy + Default>(target: &mut [T], values: &[T]) {
    let count = values.len().min(target.len());
    target[..count].copy_from_slice(&values[..count]);
    target[count..].fill(T::default());
}

/// Reads an array of the given shape out of memory where a step in each dimension moves by
/// that dimension's stride.
fn in_index_order(memory: &[f32], shape: &[usize], strides: &[usize]) -> Vec<f32> {
    let total: usize = shape.iter().product();
    let mut index = vec![0_usize; shape.len()];
    let mut values = Vec::with_capacity(total);
    for _ in 0..total {
        let offset: usize = index.iter().zip(strides).map(|(at, stride)| at * stride).sum();
        values.push(memory.get(offset).copied().unwrap_or(0.0));
        for dimension in (0..shape.len()).rev() {
            index[dimension] += 1;
            if index[dimension] < shape[dimension] {
                break;
            }
            index[dimension] = 0;
        }
    }
    values
}

fn sizes(numbers: &NSArray<NSNumber>) -> Vec<usize> {
    numbers.iter().map(|number| number.as_usize()).collect()
}

fn model_error(model: &str, error: &NSError) -> SpeechError {
    SpeechError::Model { model: model.to_owned(), reason: error.localizedDescription().to_string() }
}

#[cfg(test)]
mod tests {
    use super::{Tensor, in_index_order};

    #[test]
    fn rows_with_gaps_between_them_read_as_if_there_were_none() {
        let memory = [1.0, 2.0, 0.0, 0.0, 3.0, 4.0, 0.0, 0.0];
        assert_eq!(in_index_order(&memory, &[1, 2, 2], &[8, 4, 1]), [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn a_tensor_keeps_what_is_written_and_clears_the_rest() -> Result<(), crate::SpeechError> {
        let mut tensor = Tensor::floats(&[1, 4])?;
        tensor.fill(&[1.0, 2.0, 3.0]);
        assert_eq!(tensor.to_floats(), [1.0, 2.0, 3.0, 0.0]);
        tensor.fill(&[5.0]);
        assert_eq!(tensor.to_floats(), [5.0, 0.0, 0.0, 0.0]);
        tensor.fill(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(tensor.to_floats(), [1.0, 2.0, 3.0, 4.0]);
        Ok(())
    }

    #[test]
    fn an_integer_tensor_holds_its_number() -> Result<(), crate::SpeechError> {
        let mut tensor = Tensor::integer(2, 7)?;
        assert_eq!(tensor.first_integer(), 7);
        tensor.set_integer(8192);
        assert_eq!(tensor.first_integer(), 8192);
        Ok(())
    }
}
