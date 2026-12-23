// Offline OpenVINO worker. No user strings, paths, table cells or model paths
// are accepted. Stdin is a count followed by 16 IEEE-754 features per pair.
#include <openvino/c/openvino.h>
#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

#include "ir.hpp"
static constexpr size_t D = 16, batch = 64;
static constexpr double coefficients[] = {
#include "weights.inc"
};
static_assert(sizeof(coefficients)/sizeof(double) == D*D+2*D+1);
static_assert(sizeof(float) == 4);
using Pair = std::array<float, D>;

enum Failure { BadInput=2, NoDevice=10, Compile=11, Infer=12, WrongDevice=13, Mismatch=14 };

static void check(ov_status_e status, Failure failure) {
    if (status != OK) throw failure;
}
static bool correct(const std::string& device, const char* expected) {
    if (device == expected) return true;
    const auto prefix = std::string(expected) + ".";
    return device.rfind(prefix, 0) == 0 && device.size() > prefix.size() &&
        device.find_first_not_of("0123456789", prefix.size()) == std::string::npos;
}

struct Engine {
    std::array<float, D*D+2*D+1> w{};
    std::array<Pair, batch> input{};
    ov_core_t* core=nullptr;
    ov_tensor_t *weights=nullptr, *data=nullptr, *result=nullptr;
    ov_model_t* model=nullptr;
    ov_compiled_model_t* compiled=nullptr;
    ov_infer_request_t* request=nullptr;
    const char* target=nullptr;

    ~Engine() {
        if (result) ov_tensor_free(result);
        if (request) ov_infer_request_free(request);
        if (data) ov_tensor_free(data);
        if (compiled) ov_compiled_model_free(compiled);
        if (model) ov_model_free(model);
        if (weights) ov_tensor_free(weights);
        if (core) ov_core_free(core);
    }

    void setup(const char* device) {
        target=device;
        check(ov_core_create(&core), NoDevice);
        ov_available_devices_t available{};
        check(ov_core_get_available_devices(core,&available), NoDevice);
        bool found=false;
        for (size_t i=0; i<available.size; ++i) found |= correct(available.devices[i],target);
        ov_available_devices_free(&available);
        if (!found) throw NoDevice;

        for (size_t i=0; i<w.size(); ++i) w[i]=static_cast<float>(coefficients[i]);
        int64_t bytes[]={static_cast<int64_t>(sizeof(w))}, shape[]={batch,D};
        check(ov_tensor_create_from_host_ptr(U8,{1,bytes},w.data(),&weights), Compile);
        check(ov_core_read_model_from_memory_buffer(core,graph,sizeof(graph)-1,weights,&model), Compile);
        // Explicit NPU only for production. Never allow AUTO or a CPU fallback
        // inside OpenVINO. The parent has a separate, checked Rust fallback.
        check(ov_core_compile_model(core,model,target,0,&compiled), Compile);
        check(ov_compiled_model_create_infer_request(compiled,&request), Infer);
        check(ov_tensor_create_from_host_ptr(F32,{2,shape},input.data(),&data), Infer);
        check(ov_infer_request_set_input_tensor(request,data), Infer);
    }

    std::vector<float> run(const std::vector<Pair>& pairs) {
        std::vector<float> scores;
        for (size_t i=0; i<pairs.size(); i+=batch) {
            const auto n=std::min(batch,pairs.size()-i);
            input.fill({});
            std::copy_n(pairs.data()+i,n,input.data());
            check(ov_infer_request_infer(request), Infer);
            check(ov_infer_request_get_output_tensor(request,&result), Infer);
            size_t count=0;
            check(ov_tensor_get_size(result,&count), Infer);
            if (count!=batch) throw Infer;
            void* out=nullptr;
            check(ov_tensor_data(result,&out), Infer);
            const auto* q=static_cast<const float*>(out);
            scores.insert(scores.end(),q,q+n);
            ov_tensor_free(result);
            result=nullptr;
        }
        char* value=nullptr;
        check(ov_compiled_model_get_property(compiled,"EXECUTION_DEVICES",&value), WrongDevice);
        const bool verified=value && correct(value,target);
        if (value) ov_free(value);
        if (!verified) throw WrongDevice;
        return scores;
    }
};

// Reference for the standalone hardware check. Live requests are checked
// separately by the parent using the same weights on the Rust CPU path.
static float reference(const Pair& x) {
    double z=coefficients[D*D+2*D];
    for (size_t j=0;j<D;++j) {
        double h=coefficients[D*D+j];
        for (size_t i=0;i<D;++i) h+=x[i]*coefficients[j*D+i];
        z+=std::max(0.,h)*coefficients[D*D+D+j];
    }
    return static_cast<float>(1./(1.+std::exp(-z)));
}

int main(int argc, char** argv) try {
    const std::string mode=argc==2?argv[1]:"";
    const bool cpu=mode=="--self-test-cpu", test=cpu||mode=="--self-test";
    std::vector<Pair> pairs;
    if (test) {
        pairs.resize(batch+3);
        uint32_t state=42;
        for (auto& x:pairs) for (auto& value:x) {
            state=state*1664525u+1013904223u;
            value=static_cast<float>(state>>24)/255.f;
        }
    } else {
        if (mode!="--infer") throw BadInput;
#ifdef _WIN32
        _setmode(_fileno(stdin),_O_BINARY);
        _setmode(_fileno(stdout),_O_BINARY);
#endif
        uint32_t n=0;
        if (std::fread(&n,sizeof(n),1,stdin)!=1 || !n || n>8192) throw BadInput;
        pairs.resize(n);
        if (std::fread(pairs.data(),sizeof(Pair),n,stdin)!=n) throw BadInput;
        for (const auto& x:pairs) for (const auto v:x)
            if (!std::isfinite(v) || v<0 || v>1) throw BadInput;
    }
    const auto start=std::chrono::steady_clock::now();
    Engine engine;
    engine.setup(cpu?"CPU":"NPU");
    const auto result=engine.run(pairs);
    if (test) {
        float error=0;
        for (size_t i=0;i<pairs.size();++i) {
            if (!std::isfinite(result[i])) throw Mismatch;
            error=std::max(error,std::abs(result[i]-reference(pairs[i])));
        }
        if (error>0.02f) throw Mismatch;
        const auto ms=std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now()-start).count();
        std::printf("EXECUTION_DEVICES=%s pairs=%zu max_abs_error=%.6f elapsed_ms=%lld\n",
            engine.target,pairs.size(),error,static_cast<long long>(ms));
    } else {
        if (std::fwrite("NPU1",1,4,stdout)!=4 ||
            std::fwrite(result.data(),sizeof(float),result.size(),stdout)!=result.size()) throw Infer;
    }
    return 0;
} catch (Failure status) {
    std::fprintf(stderr,"OpenVINO device check failed (code %d)\n",static_cast<int>(status));
    return status;
} catch (...) {
    return Infer;
}
