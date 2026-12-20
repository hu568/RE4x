// C API around the RealESRGAN (ncnn) engine, for use from the FFmpeg filter.
// Part of RE4x ffmpeg-realesrgan (adopted from GitHub issue #3).
//
// The engine (realesrgan.cpp) is compiled for BGR(A) input/output on
// Windows and for RGB(A) input/output elsewhere (see load()'s shader
// specialization and the PIXEL_* switches in process()). The public
// functions below have a platform-independent byte order contract:
//
//   realesrgan_process()      takes/returns BGR24
//   realesrgan_process_rgba() takes/returns RGBA (alpha last)
//
// The minimal R/B adjustment is done here, so the C filter never needs a
// platform #ifdef and Linux output cannot end up red/blue swapped.

#include "realesrgan_capi.h"

#include "realesrgan.h"
#include "gpu.h"

#include <stdio.h>
#include <string.h>
#include <string>
#include <algorithm>
#include <utility>
#include <vector>

#ifdef _WIN32
#include <windows.h>
#endif

struct realesrgan_ctx
{
    RealESRGAN* esrgan;
    std::vector<unsigned char> outbuf;
    std::vector<unsigned char> swap_in; // R/B-swapped engine input, only when needed
    int w;
    int h;
    int channels;
    int scale;
    int prepadding;
};

static int g_gpu_instance_refs = 0;

#ifdef _WIN32
static std::wstring utf8_to_wide(const char* s)
{
    std::string str(s ? s : "");
    if (str.empty())
        return std::wstring();
    int n = MultiByteToWideChar(CP_UTF8, 0, str.c_str(), (int)str.size(), NULL, 0);
    std::wstring ws(n, L'\0');
    if (n > 0)
        MultiByteToWideChar(CP_UTF8, 0, str.c_str(), (int)str.size(), &ws[0], n);
    return ws;
}
#endif

static void release_gpu_instance()
{
    if (g_gpu_instance_refs > 0)
    {
        g_gpu_instance_refs--;
        if (g_gpu_instance_refs == 0)
            ncnn::destroy_gpu_instance();
    }
}

// The engine's native channel order: BGR(A) on Windows, RGB(A) elsewhere.
#ifdef _WIN32
#define RE4X_ENGINE_NATIVE_IS_BGR 1
#else
#define RE4X_ENGINE_NATIVE_IS_BGR 0
#endif

// Copy pixels swapping the R and B components, preserving G (and A).
static void swap_rb_copy(const unsigned char* src, unsigned char* dst,
                         size_t npixels, int channels)
{
    for (size_t i = 0; i < npixels; i++)
    {
        const unsigned char* s = src + i * (size_t)channels;
        unsigned char* d = dst + i * (size_t)channels;
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        if (channels == 4)
            d[3] = s[3];
    }
}

static void swap_rb_inplace(unsigned char* p, size_t npixels, int channels)
{
    for (size_t i = 0; i < npixels; i++)
    {
        unsigned char* q = p + i * (size_t)channels;
        std::swap(q[0], q[2]);
    }
}

extern "C" {

realesrgan_ctx* realesrgan_create(const char* model_path, const char* model_name,
                                  int gpuid, int tilesize, int tta_mode,
                                  int* out_scale, char* errbuf, int errbuf_size)
{
    try
    {
        if (g_gpu_instance_refs == 0)
            ncnn::create_gpu_instance();
        g_gpu_instance_refs++;

        int gpu = gpuid;
        if (gpu < 0)
            gpu = ncnn::get_default_gpu_index();
        if (gpu < 0 || gpu >= ncnn::get_gpu_count())
        {
            release_gpu_instance();
            if (errbuf && errbuf_size > 0)
                snprintf(errbuf, errbuf_size, "no vulkan gpu available");
            return NULL;
        }

        RealESRGAN* esrgan = new RealESRGAN(gpu, tta_mode != 0);

#ifdef _WIN32
        std::wstring wpath = utf8_to_wide(model_path);
        std::wstring wname = utf8_to_wide(model_name);
        std::wstring parampath = wpath + L"/" + wname + L".param";
        std::wstring modelpath = wpath + L"/" + wname + L".bin";
#else
        std::string wpath(model_path ? model_path : "");
        std::string wname(model_name ? model_name : "");
        std::string parampath = wpath + "/" + wname + ".param";
        std::string modelpath = wpath + "/" + wname + ".bin";
#endif

        int load_rc = esrgan->load(parampath, modelpath);
        if (load_rc != 0)
        {
            delete esrgan;
            release_gpu_instance();
            if (errbuf && errbuf_size > 0)
                snprintf(errbuf, errbuf_size,
                         "model '%s' failed to load from '%s' "
                         "(missing or corrupt .param/.bin)",
                         model_name ? model_name : "(null)",
                         model_path ? model_path : "(null)");
            return NULL;
        }

        esrgan->scale = 4;

        if (tilesize == 0)
        {
            // auto tilesize policy, mirrors the engine main.cpp
            uint32_t heap_budget = ncnn::get_gpu_device(gpu)->get_heap_budget();
            if (heap_budget > 1900)
                tilesize = 200;
            else if (heap_budget > 550)
                tilesize = 100;
            else if (heap_budget > 190)
                tilesize = 64;
            else
                tilesize = 32;
        }
        esrgan->tilesize = tilesize;

        int prepadding = 10;
        {
            std::string mname(model_name ? model_name : "");
            if (mname.find("spanv2") != std::string::npos)
                prepadding = 16; // spanv2 receptive field 33 -> (33-1)/2
        }
        esrgan->prepadding = prepadding;

        realesrgan_ctx* rc = new realesrgan_ctx();
        rc->esrgan = esrgan;
        rc->w = 0;
        rc->h = 0;
        rc->channels = 0;
        rc->scale = 4;
        rc->prepadding = prepadding;
        if (out_scale)
            *out_scale = 4;
        return rc;
    }
    catch (const std::exception& e)
    {
        if (errbuf && errbuf_size > 0)
            snprintf(errbuf, errbuf_size, "%s", e.what());
    }
    catch (...)
    {
        if (errbuf && errbuf_size > 0)
            snprintf(errbuf, errbuf_size, "unknown ncnn error");
    }
    release_gpu_instance();
    return NULL;
}

// Feed pixels already laid out in the engine's native channel order.
static int realesrgan_process_native(realesrgan_ctx* rc,
                                     const unsigned char* in_native, int w, int h,
                                     int channels, unsigned char* out_native)
{
    const int scale = rc->scale;

    // The engine tiles each image with a fixed `prepadding` mirror border whose
    // preproc shader reflects coordinates as (n-1) - |x-(n-1)|. That expression
    // only stays inside [0, n-1] while the border (prepadding) is <= n-1. For an
    // input narrower or shorter than prepadding+1 the reflected index runs
    // negative, so the model reads out of bounds: 1x1 comes out completely black
    // and other sub-preprocessing sizes get colour-shifted (the legacy standalone
    // engine produces byte-identical garbage, so this is not a filter-only
    // regression). Pad such inputs up to prepadding+1 per axis by edge
    // replication, run inference, then crop the original region back out.
    // Inputs already >= prepadding+1 in both axes take the untouched fast path.
    const int minp = rc->prepadding > 0 ? rc->prepadding + 1 : 2;
    if (w < minp || h < minp)
    {
        const int pw = std::max(w, minp);
        const int ph = std::max(h, minp);
        const int ow = w * scale;
        const int oh = h * scale;
        const int pow_ = pw * scale;

        std::vector<unsigned char> pin((size_t)pw * ph * channels);
        for (int y = 0; y < ph; y++)
        {
            const int sy = std::min(y, h - 1);
            const unsigned char* srow = in_native + (size_t)sy * w * channels;
            unsigned char* drow = pin.data() + (size_t)y * pw * channels;
            for (int x = 0; x < pw; x++)
            {
                const int sx = std::min(x, w - 1);
                memcpy(drow + (size_t)x * channels, srow + (size_t)sx * channels,
                       (size_t)channels);
            }
        }

        std::vector<unsigned char> pout((size_t)pow_ * (ph * scale) * channels);
        ncnn::Mat inimage = ncnn::Mat(pw, ph, pin.data(), (size_t)channels, channels);
        ncnn::Mat outimage = ncnn::Mat(pow_, ph * scale, pout.data(), (size_t)channels, channels);
        rc->esrgan->process(inimage, outimage);

        for (int y = 0; y < oh; y++)
            memcpy(out_native + (size_t)y * ow * channels,
                   pout.data() + (size_t)y * pow_ * channels,
                   (size_t)ow * channels);
        return 0;
    }

    const size_t out_elems = (size_t)w * scale * h * scale * channels;

    if (rc->w != w || rc->h != h || rc->channels != channels)
    {
        rc->outbuf.resize(out_elems);
        rc->w = w;
        rc->h = h;
        rc->channels = channels;
    }
    if (rc->outbuf.size() != out_elems)
        rc->outbuf.resize(out_elems);

    // Same ncnn::Mat layout as the engine's main.cpp: packed 3/4-channel
    // pixels, one element per pixel (elemsize == elempack == channels).
    ncnn::Mat inimage = ncnn::Mat(w, h, (void*)in_native, (size_t)channels, channels);
    ncnn::Mat outimage = ncnn::Mat(w * scale, h * scale, rc->outbuf.data(), (size_t)channels, channels);

    rc->esrgan->process(inimage, outimage);

    memcpy(out_native, rc->outbuf.data(), out_elems);
    return 0;
}

int realesrgan_process(realesrgan_ctx* rc,
                       const unsigned char* in_bgr, int w, int h,
                       unsigned char* out_bgr)
{
    if (!rc || !rc->esrgan || !in_bgr || !out_bgr || w <= 0 || h <= 0)
        return -1;
    try
    {
#if RE4X_ENGINE_NATIVE_IS_BGR
        return realesrgan_process_native(rc, in_bgr, w, h, 3, out_bgr);
#else
        // Engine wants RGB: adapt the caller's BGR24 input, then adapt the
        // engine's RGB output back to the BGR24 contract.
        const int scale = rc->scale;
        const size_t npixels_in = (size_t)w * h;
        rc->swap_in.resize(npixels_in * 3);
        swap_rb_copy(in_bgr, rc->swap_in.data(), npixels_in, 3);
        int ret = realesrgan_process_native(rc, rc->swap_in.data(), w, h, 3, out_bgr);
        if (ret == 0)
            swap_rb_inplace(out_bgr, npixels_in * (size_t)scale * scale, 3);
        return ret;
#endif
    }
    catch (...)
    {
        return -1;
    }
}

int realesrgan_process_rgba(realesrgan_ctx* rc,
                            const unsigned char* in_rgba, int w, int h,
                            unsigned char* out_rgba)
{
    if (!rc || !rc->esrgan || !in_rgba || !out_rgba || w <= 0 || h <= 0)
        return -1;
    try
    {
#if RE4X_ENGINE_NATIVE_IS_BGR
        // Engine wants BGRA on Windows: adapt RGBA in, BGRA out -> RGBA.
        const int scale = rc->scale;
        const size_t npixels_in = (size_t)w * h;
        rc->swap_in.resize(npixels_in * 4);
        swap_rb_copy(in_rgba, rc->swap_in.data(), npixels_in, 4);
        int ret = realesrgan_process_native(rc, rc->swap_in.data(), w, h, 4, out_rgba);
        if (ret == 0)
            swap_rb_inplace(out_rgba, npixels_in * (size_t)scale * scale, 4);
        return ret;
#else
        return realesrgan_process_native(rc, in_rgba, w, h, 4, out_rgba);
#endif
    }
    catch (...)
    {
        return -1;
    }
}

void realesrgan_destroy(realesrgan_ctx* rc)
{
    if (!rc)
        return;
    delete rc->esrgan;
    delete rc;
    release_gpu_instance();
}

} // extern "C"
