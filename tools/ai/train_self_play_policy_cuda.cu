#include <cublas_v2.h>
#include <cuda_runtime.h>

#include <algorithm>
#include <cmath>
#include <iostream>
#include <limits>
#include <stdexcept>
#include <string>
#include <vector>

namespace {
#ifdef WARZONE_POLICY_ENTITIES
constexpr int inputs = 104, hidden = 48;
#else
constexpr int inputs = 32, hidden = 16;
#endif
constexpr int parameters = inputs * hidden + 2 * hidden;
constexpr int threads = 128;
constexpr int batch_size = 64;

void check(cudaError_t error) {
  if (error != cudaSuccess)
    throw std::runtime_error(cudaGetErrorString(error));
}

void check(cublasStatus_t error) {
  if (error != CUBLAS_STATUS_SUCCESS)
    throw std::runtime_error("cuBLAS error " + std::to_string(error));
}

template <class T> class DeviceBuffer {
public:
  explicit DeviceBuffer(size_t count) {
    check(cudaMalloc(&data, count * sizeof(T)));
  }
  explicit DeviceBuffer(const std::vector<T> &host)
      : DeviceBuffer(host.size()) {
    check(cudaMemcpy(data, host.data(), host.size() * sizeof(T),
                     cudaMemcpyHostToDevice));
  }
  ~DeviceBuffer() { cudaFree(data); }
  DeviceBuffer(const DeviceBuffer &) = delete;
  DeviceBuffer &operator=(const DeviceBuffer &) = delete;
  T *data = nullptr;
};

struct Blas {
  Blas() { check(cublasCreate(&handle)); }
  ~Blas() { cublasDestroy(handle); }
  cublasHandle_t handle;
};

template <class T> std::vector<T> read(size_t count) {
  std::vector<T> values(count);
  if (!std::cin.read(reinterpret_cast<char *>(values.data()),
                     count * sizeof(T)))
    throw std::runtime_error("Incomplete policy input");
  return values;
}

__global__ void relu(float *values, const float *bias, int count) {
  int i = blockIdx.x * blockDim.x + threadIdx.x;
  if (i < count)
    values[i] = fmaxf(0.f, values[i] + bias[i % hidden]);
}

__global__ void score_gradient(const float *scores, const float *targets,
                               const int *offsets, float *gradient,
                               int groups) {
  __shared__ float scratch[threads], target_sums[threads];
  int lane = threadIdx.x;
  int begin = offsets[blockIdx.x] - offsets[0];
  int end = offsets[blockIdx.x + 1] - offsets[0];
  float maximum = -INFINITY;
  for (int i = begin + lane; i < end; i += threads)
    maximum = fmaxf(maximum, scores[i]);
  scratch[lane] = maximum;
  __syncthreads();
  for (int stride = threads / 2; stride > 0; stride /= 2) {
    if (lane < stride)
      scratch[lane] = fmaxf(scratch[lane], scratch[lane + stride]);
    __syncthreads();
  }
  maximum = scratch[0];
  __syncthreads();
  float probabilities = 0, weight = 0;
  for (int i = begin + lane; i < end; i += threads) {
    probabilities += expf(scores[i] - maximum);
    weight += targets[i];
  }
  scratch[lane] = probabilities;
  target_sums[lane] = weight;
  __syncthreads();
  for (int stride = threads / 2; stride > 0; stride /= 2) {
    if (lane < stride) {
      scratch[lane] += scratch[lane + stride];
      target_sums[lane] += target_sums[lane + stride];
    }
    __syncthreads();
  }
  for (int i = begin + lane; i < end; i += threads) {
    gradient[i] =
        (target_sums[0] * expf(scores[i] - maximum) / scratch[0] - targets[i]) /
        groups;
  }
}

__global__ void relu_gradient(const float *values, const float *output,
                              const float *gradient, float *result, int count) {
  int i = blockIdx.x * blockDim.x + threadIdx.x;
  if (i < count)
    result[i] =
        values[i] > 0.f ? gradient[i / hidden] * output[i % hidden] : 0.f;
}

__global__ void bias_gradient(const float *gradient, float *result, int rows) {
  __shared__ float scratch[threads];
  int lane = threadIdx.x, neuron = blockIdx.x;
  float total = 0;
  for (int i = lane; i < rows; i += threads)
    total += gradient[i * hidden + neuron];
  scratch[lane] = total;
  __syncthreads();
  for (int stride = threads / 2; stride > 0; stride /= 2) {
    if (lane < stride)
      scratch[lane] += scratch[lane + stride];
    __syncthreads();
  }
  if (lane == 0)
    result[neuron] = scratch[0];
}

__global__ void adam(float *values, const float *gradient, float *mean,
                     float *square, float rate, float correction_mean,
                     float correction_square) {
  int i = blockIdx.x * blockDim.x + threadIdx.x;
  if (i >= parameters)
    return;
  float g = gradient[i];
  mean[i] = .9f * mean[i] + .1f * g;
  square[i] = .999f * square[i] + .001f * g * g;
  values[i] -= (rate / correction_mean) * mean[i] /
               (sqrtf(square[i]) / sqrtf(correction_square) + 1.e-8f);
}

int blocks(int count) { return (count - 1) / threads + 1; }
} // namespace

int main(int argc, char **argv) {
  try {
    if (argc == 2 && std::string(argv[1]) == "--dimensions") {
      std::cout << inputs << ' ' << hidden << '\n';
      return 0;
    }
    if (argc != 2)
      throw std::runtime_error("Usage: policy_cuda LEARNING_RATE | --dimensions");
    const float rate = std::stof(argv[1]);
    if (!(rate > 0.f && rate < 1.f))
      throw std::runtime_error("Invalid learning rate");
    std::ios::sync_with_stdio(false);
    std::cin.tie(nullptr);
    auto values = read<float>(parameters);
    Blas blas;
    DeviceBuffer<float> weights(values), mean(parameters), square(parameters),
        gradient(parameters);
    check(cudaMemset(mean.data, 0, parameters * sizeof(float)));
    check(cudaMemset(square.data, 0, parameters * sizeof(float)));
    constexpr float one = 1.f, zero = 0.f;
    float *output = weights.data + inputs * hidden + hidden;
    int step = 0;
    auto export_weights = [&] {
      if (step == 0)
        throw std::runtime_error("No policy positions received");
      check(cudaMemcpy(values.data(), weights.data,
                       values.size() * sizeof(float), cudaMemcpyDeviceToHost));
      if (!std::all_of(values.begin(), values.end(),
                       [](float x) { return std::isfinite(x); }))
        throw std::runtime_error("Non-finite policy weights");
      std::cout.write(reinterpret_cast<const char *>(values.data()),
                      values.size() * sizeof(float));
      std::cout.flush();
      if (!std::cout)
        throw std::runtime_error("Could not write policy weights");
    };
    while (std::cin.peek() != std::char_traits<char>::eof()) {
      auto shape = read<int>(2);
      const int groups = shape[0], rows = shape[1];
      if (groups == 0 && rows == 0) {
        export_weights();
        continue;
      }
      if (groups <= 0 || rows < groups ||
          rows > std::numeric_limits<int>::max() / hidden)
        throw std::runtime_error("Invalid policy shard dimensions");
      auto offsets = read<int>(size_t(groups) + 1);
      if (offsets.front() != 0 || offsets.back() != rows ||
          !std::is_sorted(offsets.begin(), offsets.end()) ||
          std::adjacent_find(offsets.begin(), offsets.end()) != offsets.end())
        throw std::runtime_error("Invalid policy group boundaries");
      DeviceBuffer<float> features(read<float>(size_t(rows) * inputs));
      DeviceBuffer<float> targets(read<float>(rows));
      DeviceBuffer<int> boundaries(offsets);
      int largest = 0;
      for (int first = 0; first < groups; first += batch_size)
        largest =
            std::max(largest, offsets[std::min(groups, first + batch_size)] -
                                  offsets[first]);
      DeviceBuffer<float> activations(largest * hidden),
          hidden_gradient(largest * hidden);
      DeviceBuffer<float> scores(largest), delta(largest);
      for (int first = 0; first < groups; first += batch_size) {
        const int count = std::min(groups - first, batch_size);
        const int offset = offsets[first],
                  size = offsets[first + count] - offset;
        float *data = features.data + size_t(offset) * inputs;
        // cuBLAS sees row-major examples as a column-major features × actions
        // matrix.
        check(cublasSgemm(blas.handle, CUBLAS_OP_T, CUBLAS_OP_N, hidden, size,
                          inputs, &one, weights.data, inputs, data, inputs,
                          &zero, activations.data, hidden));
        relu<<<blocks(size * hidden), threads>>>(
            activations.data, weights.data + inputs * hidden, size * hidden);
        check(cublasSgemv(blas.handle, CUBLAS_OP_T, hidden, size, &one,
                          activations.data, hidden, output, 1, &zero,
                          scores.data, 1));
        score_gradient<<<count, threads>>>(scores.data, targets.data + offset,
                                           boundaries.data + first, delta.data,
                                           count);
        check(cublasSgemv(blas.handle, CUBLAS_OP_N, hidden, size, &one,
                          activations.data, hidden, delta.data, 1, &zero,
                          gradient.data + inputs * hidden + hidden, 1));
        relu_gradient<<<blocks(size * hidden), threads>>>(
            activations.data, output, delta.data, hidden_gradient.data,
            size * hidden);
        bias_gradient<<<hidden, threads>>>(
            hidden_gradient.data, gradient.data + inputs * hidden, size);
        check(cublasSgemm(blas.handle, CUBLAS_OP_N, CUBLAS_OP_T, inputs, hidden,
                          size, &one, data, inputs, hidden_gradient.data,
                          hidden, &zero, gradient.data, inputs));
        ++step;
        adam<<<blocks(parameters), threads>>>(
            weights.data, gradient.data, mean.data, square.data, rate,
            1.f - std::pow(.9, step), 1.f - std::pow(.999, step));
        check(cudaGetLastError());
      }
      check(cudaDeviceSynchronize());
    }
    export_weights();
    return std::cout ? 0 : 1;
  } catch (const std::exception &error) {
    std::cerr << error.what() << '\n';
    return 1;
  }
}
