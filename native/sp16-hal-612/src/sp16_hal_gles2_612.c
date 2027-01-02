/*
 * SP16:LIVE v3 — Mesa etnaviv/kmsro GBM + EGL + GLES 2.0 Presenter (Pure C11)
 * License: AGPL-3.0-only
 * Dynamically loads libgbm/libEGL/libGLESv2/libdrm via dlopen (zero Mesa headers).
 */
#if defined(__linux__)
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#include <dlfcn.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#endif
#include "sp16_hal_612.h"
#if defined(__linux__)
/* ---- Minimal local ABI types/constants (no Mesa or libdrm headers) ---- */
typedef unsigned int GLenum, GLuint, GLbitfield; typedef int GLint, GLsizei;
typedef unsigned char GLboolean; typedef char GLchar; typedef float GLfloat;
typedef ptrdiff_t GLsizeiptr; typedef int32_t EGLint;
typedef uint32_t EGLBoolean, EGLenum;
typedef void *EGLDisplay, *EGLConfig, *EGLSurface, *EGLContext;
typedef void *EGLNativeDisplayType, *EGLNativeWindowType;
struct gbm_device; struct gbm_surface; struct gbm_bo;
typedef struct gbm_device gbm_device; typedef struct gbm_surface gbm_surface;
typedef struct gbm_bo gbm_bo;
typedef union gbm_bo_handle {
    void *ptr; int32_t s32; uint32_t u32; int64_t s64; uint64_t u64;
} gbm_bo_handle;
typedef struct sp16_drm_modeinfo {
    uint32_t clock;
    uint16_t hdisplay, hsync_start, hsync_end, htotal, hskew;
    uint16_t vdisplay, vsync_start, vsync_end, vtotal, vscan;
    uint32_t vrefresh, flags, type; char name[32];
} sp16_drm_modeinfo;
enum {
    SP16_GBM_FORMAT_XRGB8888 = 0x34325258, SP16_GBM_FLAGS = 5, SP16_EGL_PLATFORM_GBM_KHR = 0x31D7,
    SP16_EGL_NONE = 0x3038, SP16_EGL_SURFACE_TYPE = 0x3033, SP16_EGL_WINDOW_BIT = 0x0004, SP16_EGL_RENDERABLE_TYPE = 0x3040,
    SP16_EGL_OPENGL_ES2_BIT = 0x0004, SP16_EGL_RED_SIZE = 0x3024, SP16_EGL_GREEN_SIZE = 0x3023, SP16_EGL_BLUE_SIZE = 0x3022,
    SP16_EGL_ALPHA_SIZE = 0x3021, SP16_EGL_DEPTH_SIZE = 0x3025, SP16_EGL_CONTEXT_CLIENT_VERSION = 0x3098, SP16_EGL_OPENGL_ES_API = 0x30A0,
    SP16_GL_FRAGMENT_SHADER = 0x8B30, SP16_GL_VERTEX_SHADER = 0x8B31, SP16_GL_COMPILE_STATUS = 0x8B81, SP16_GL_LINK_STATUS = 0x8B82,
    SP16_GL_ARRAY_BUFFER = 0x8892, SP16_GL_DYNAMIC_DRAW = 0x88E8, SP16_GL_FLOAT = 0x1406, SP16_GL_TRIANGLES = 0x0004,
    SP16_GL_TEXTURE_2D = 0x0DE1, SP16_GL_TEXTURE0 = 0x84C0, SP16_GL_TEXTURE_MIN_FILTER = 0x2801, SP16_GL_TEXTURE_MAG_FILTER = 0x2800,
    SP16_GL_LINEAR = 0x2601, SP16_GL_TEXTURE_WRAP_S = 0x2802, SP16_GL_TEXTURE_WRAP_T = 0x2803, SP16_GL_CLAMP_TO_EDGE = 0x812F,
    SP16_GL_UNPACK_ALIGNMENT = 0x0CF5, SP16_GL_PACK_ALIGNMENT = 0x0D05, SP16_GL_ALPHA = 0x1906, SP16_GL_RGBA = 0x1908,
    SP16_GL_UNSIGNED_BYTE = 0x1401, SP16_GL_SCISSOR_TEST = 0x0C11, SP16_GL_COLOR_BUFFER_BIT = 0x4000,
    SP16_GL_BLEND = 0x0BE2, SP16_GL_SRC_ALPHA = 0x0302, SP16_GL_ONE_MINUS_SRC_ALPHA = 0x0303, SP16_DRM_PAGE_FLIP_EVENT = 0x01,
    SP16_DRM_EVENT_FLIP_COMPLETE = 0x02, SP16_DRM_FLIP_TIMEOUT_MS = 18, SP16_DAMAGE_MAX = 64, SP16_FB_CACHE_MAX = 8
};
typedef void *(*gbm_create_device_fn)(int); typedef void (*gbm_device_destroy_fn)(gbm_device *);
typedef gbm_surface *(*gbm_surface_create_fn)(gbm_device *, uint32_t, uint32_t, uint32_t, uint32_t); typedef void (*gbm_surface_destroy_fn)(gbm_surface *);
typedef gbm_bo *(*gbm_lock_front_fn)(gbm_surface *); typedef void (*gbm_release_buffer_fn)(gbm_surface *, gbm_bo *); typedef gbm_bo_handle (*gbm_bo_get_handle_fn)(gbm_bo *);
typedef uint32_t (*gbm_bo_get_stride_fn)(gbm_bo *); typedef EGLDisplay (*egl_get_platform_display_ext_fn)(EGLenum, void *, const EGLint *);
typedef EGLDisplay (*egl_get_display_fn)(EGLNativeDisplayType); typedef EGLBoolean (*egl_initialize_fn)(EGLDisplay, EGLint *, EGLint *);
typedef EGLBoolean (*egl_terminate_fn)(EGLDisplay); typedef EGLBoolean (*egl_bind_api_fn)(EGLenum); typedef EGLBoolean (*egl_choose_config_fn)(EGLDisplay, const EGLint *, EGLConfig *, EGLint, EGLint *);
typedef EGLContext (*egl_create_context_fn)(EGLDisplay, EGLConfig, EGLContext, const EGLint *); typedef EGLBoolean (*egl_destroy_context_fn)(EGLDisplay, EGLContext);
typedef EGLSurface (*egl_create_window_surface_fn)(EGLDisplay, EGLConfig, EGLNativeWindowType, const EGLint *); typedef EGLBoolean (*egl_destroy_surface_fn)(EGLDisplay, EGLSurface);
typedef EGLBoolean (*egl_make_current_fn)(EGLDisplay, EGLSurface, EGLSurface, EGLContext); typedef EGLBoolean (*egl_swap_interval_fn)(EGLDisplay, EGLint);
typedef EGLBoolean (*egl_swap_buffers_fn)(EGLDisplay, EGLSurface); typedef EGLBoolean (*egl_swap_damage_fn)(EGLDisplay, EGLSurface, const EGLint *, EGLint);
typedef void *(*egl_get_proc_address_fn)(const char *); typedef GLuint (*gl_create_shader_fn)(GLenum); typedef void (*gl_shader_source_fn)(GLuint, GLsizei, const GLchar *const *, const GLint *);
typedef void (*gl_uint_fn)(GLuint); typedef void (*gl_get_iv_fn)(GLuint, GLenum, GLint *); typedef GLuint (*gl_create_program_fn)(void);
typedef void (*gl_attach_shader_fn)(GLuint, GLuint); typedef void (*gl_delete_fn)(GLuint); typedef GLint (*gl_get_location_fn)(GLuint, const GLchar *);
typedef void (*gl_uniform_1i_fn)(GLint, GLint); typedef void (*gl_uniform_2f_fn)(GLint, GLfloat, GLfloat); typedef void (*gl_gen_fn)(GLsizei, GLuint *);
typedef void (*gl_delete_arr_fn)(GLsizei, const GLuint *); typedef void (*gl_bind_fn)(GLenum, GLuint); typedef void (*gl_buffer_data_fn)(GLenum, GLsizeiptr, const void *, GLenum);
typedef void (*gl_vertex_attrib_ptr_fn)(GLuint, GLint, GLenum, GLboolean, GLsizei, const void *); typedef void (*gl_draw_arrays_fn)(GLenum, GLint, GLsizei);
typedef void (*gl_viewport_fn)(GLint, GLint, GLsizei, GLsizei); typedef void (*gl_set4f_fn)(GLfloat, GLfloat, GLfloat, GLfloat); typedef void (*gl_bitfield_fn)(GLbitfield);
typedef void (*gl_enum_fn)(GLenum); typedef void (*gl_scissor_fn)(GLint, GLint, GLsizei, GLsizei); typedef void (*gl_tex_param_fn)(GLenum, GLenum, GLint);
typedef void (*gl_tex_image_fn)(GLenum, GLint, GLint, GLsizei, GLsizei, GLint, GLenum, GLenum, const void *); typedef void (*gl_pixel_store_fn)(GLenum, GLint);
typedef void (*gl_read_pixels_fn)(GLint, GLint, GLsizei, GLsizei, GLenum, GLenum, void *); typedef void (*gl_blend_func_fn)(GLenum, GLenum); typedef int (*drm_add_fb_fn)(int, uint32_t, uint32_t, uint8_t, uint8_t, uint32_t, uint32_t, uint32_t *);
typedef int (*drm_rm_fb_fn)(int, uint32_t); typedef int (*drm_set_crtc_fn)(int, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t *, int, sp16_drm_modeinfo *);
typedef int (*drm_page_flip_fn)(int, uint32_t, uint32_t, uint32_t, void *);
typedef struct sp16_gbm_api {
    gbm_create_device_fn create_device; gbm_device_destroy_fn device_destroy; gbm_surface_create_fn surface_create;
    gbm_surface_destroy_fn surface_destroy; gbm_lock_front_fn lock_front; gbm_release_buffer_fn release_buffer;
    gbm_bo_get_handle_fn bo_get_handle; gbm_bo_get_stride_fn bo_get_stride;
} sp16_gbm_api_t;
typedef struct sp16_egl_api {
    egl_get_platform_display_ext_fn get_platform_display_ext; egl_get_display_fn get_display; egl_initialize_fn initialize;
    egl_terminate_fn terminate; egl_bind_api_fn bind_api; egl_choose_config_fn choose_config; egl_create_context_fn create_context;
    egl_destroy_context_fn destroy_context; egl_create_window_surface_fn create_window_surface; egl_destroy_surface_fn destroy_surface;
    egl_make_current_fn make_current; egl_swap_interval_fn swap_interval; egl_swap_buffers_fn swap_buffers;
    egl_swap_damage_fn swap_buffers_damage; egl_get_proc_address_fn get_proc_address;
} sp16_egl_api_t;
typedef struct sp16_gl_api {
    gl_create_shader_fn create_shader; gl_shader_source_fn shader_source; gl_uint_fn compile_shader, link_program, use_program, enable_attrib;
    gl_get_iv_fn get_shader_iv, get_program_iv; gl_create_program_fn create_program; gl_attach_shader_fn attach_shader;
    gl_delete_fn delete_shader, delete_program; gl_get_location_fn get_attrib_location, get_uniform_location;
    gl_uniform_1i_fn uniform_1i; gl_uniform_2f_fn uniform_2f; gl_gen_fn gen_buffers, gen_textures;
    gl_delete_arr_fn delete_buffers, delete_textures; gl_bind_fn bind_buffer, bind_texture; gl_buffer_data_fn buffer_data;
    gl_vertex_attrib_ptr_fn vertex_attrib_ptr; gl_draw_arrays_fn draw_arrays; gl_viewport_fn viewport;
    gl_set4f_fn clear_color; gl_bitfield_fn clear; gl_enum_fn enable, disable, active_texture; gl_scissor_fn scissor;
    gl_tex_param_fn tex_parameter_i; gl_tex_image_fn tex_image_2d; gl_pixel_store_fn pixel_store_i; gl_read_pixels_fn read_pixels;
    gl_blend_func_fn blend_func;
} sp16_gl_api_t;
typedef struct sp16_drm_api {
    drm_add_fb_fn add_fb; drm_rm_fb_fn rm_fb; drm_set_crtc_fn set_crtc; drm_page_flip_fn page_flip;
} sp16_drm_api_t;
struct sp16_hw_gles2 {
    void *lib_gbm, *lib_egl, *lib_gles2, *lib_drm;
    sp16_gbm_api_t gbm; sp16_egl_api_t egl; sp16_gl_api_t gl; sp16_drm_api_t drm;
    gbm_device *gbm_dev; gbm_surface *gbm_surf; gbm_bo *prev_bo;
    EGLDisplay egl_disp; EGLConfig egl_cfg; EGLContext egl_ctx; EGLSurface egl_surf;
    int drm_fd; uint32_t conn_id, crtc_id, crtc_set; sp16_drm_modeinfo mode;
    uint32_t width, height; GLuint programs[2];
    GLint loc_atlas[2], loc_pos[2], loc_uv[2], loc_col[2];
    GLuint atlas_tex, vbos[3]; gbm_bo *fb_bo[SP16_FB_CACHE_MAX];
    uint32_t fb_id[SP16_FB_CACHE_MAX], fb_count;
};
extern int sp16_hw_display_get_drm_target(
    const sp16_hw_display_t *disp, int *out_fd, uint32_t *out_conn_id,
    uint32_t *out_crtc_id, void *out_mode_info, uint32_t mode_info_cap);
static int sp16_gles2_bind_proc(void *sym, void *out, size_t out_size)
{
    if (sym == NULL || out == NULL || out_size != sizeof(sym)) return 0;
    memcpy(out, &sym, out_size);
    return 1;
}
#define SP16_SYM(h, field, name) sp16_gles2_bind_proc(dlsym((h), (name)), &(field), sizeof(field))
static uint64_t sp16_gles2_now_ms(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0u;
    return (uint64_t)ts.tv_sec * 1000u + (uint64_t)(ts.tv_nsec / 1000000L);
}
static GLuint sp16_gles2_build_program(
    sp16_hw_gles2_t *ctx, const char *vs_src, const char *fs_src,
    GLint *loc_atlas, GLint *loc_pos, GLint *loc_uv, GLint *loc_col)
{
    sp16_gl_api_t *g = &ctx->gl; GLuint prog; GLint ok = 0;
    GLuint vs = g->create_shader(SP16_GL_VERTEX_SHADER), fs = g->create_shader(SP16_GL_FRAGMENT_SHADER);
    if (vs == 0u || fs == 0u) {
        if (vs != 0u) g->delete_shader(vs);
        if (fs != 0u) g->delete_shader(fs);
        return 0u;
    }
    g->shader_source(vs, 1, &vs_src, NULL); g->compile_shader(vs); g->get_shader_iv(vs, SP16_GL_COMPILE_STATUS, &ok);
    if (ok != 0) { g->shader_source(fs, 1, &fs_src, NULL); g->compile_shader(fs); g->get_shader_iv(fs, SP16_GL_COMPILE_STATUS, &ok); }
    if (ok == 0) { g->delete_shader(vs); g->delete_shader(fs); return 0u; }
    prog = g->create_program();
    if (prog == 0u) { g->delete_shader(vs); g->delete_shader(fs); return 0u; }
    g->attach_shader(prog, vs); g->attach_shader(prog, fs); g->link_program(prog);
    ok = 0; g->get_program_iv(prog, SP16_GL_LINK_STATUS, &ok); g->delete_shader(vs); g->delete_shader(fs);
    if (ok == 0) { g->delete_program(prog); return 0u; }
    *loc_atlas = g->get_uniform_location(prog, "u_atlas");
    *loc_pos = g->get_attrib_location(prog, "a_pos"); *loc_uv = g->get_attrib_location(prog, "a_uv");
    *loc_col = g->get_attrib_location(prog, "a_color");
    if (*loc_pos < 0 || *loc_uv < 0 || *loc_col < 0) { g->delete_program(prog); return 0u; }
    return prog;
}
static void sp16_gles2_teardown(sp16_hw_gles2_t *ctx)
{
    if (ctx == NULL) return;
    if (ctx->egl.make_current != NULL && ctx->egl_disp != NULL && ctx->egl_ctx != NULL) {
        if (ctx->gl.delete_buffers != NULL && ctx->vbos[0] != 0u) ctx->gl.delete_buffers(3, ctx->vbos);
        if (ctx->gl.delete_textures != NULL && ctx->atlas_tex != 0u) ctx->gl.delete_textures(1, &ctx->atlas_tex);
        for (uint32_t i = 0u; i < 2u; ++i)
            if (ctx->gl.delete_program != NULL && ctx->programs[i] != 0u) ctx->gl.delete_program(ctx->programs[i]);
        (void)ctx->egl.make_current(ctx->egl_disp, NULL, NULL, NULL);
    }
    if (ctx->drm.rm_fb != NULL && ctx->drm_fd >= 0)
        for (uint32_t i = 0u; i < ctx->fb_count; ++i)
            if (ctx->fb_id[i] != 0u) (void)ctx->drm.rm_fb(ctx->drm_fd, ctx->fb_id[i]);
    if (ctx->gbm.release_buffer != NULL && ctx->gbm_surf != NULL && ctx->prev_bo != NULL)
        ctx->gbm.release_buffer(ctx->gbm_surf, ctx->prev_bo);
    if (ctx->egl.destroy_surface != NULL && ctx->egl_disp != NULL && ctx->egl_surf != NULL)
        (void)ctx->egl.destroy_surface(ctx->egl_disp, ctx->egl_surf);
    if (ctx->egl.destroy_context != NULL && ctx->egl_disp != NULL && ctx->egl_ctx != NULL)
        (void)ctx->egl.destroy_context(ctx->egl_disp, ctx->egl_ctx);
    if (ctx->egl.terminate != NULL && ctx->egl_disp != NULL) (void)ctx->egl.terminate(ctx->egl_disp);
    if (ctx->gbm.surface_destroy != NULL && ctx->gbm_surf != NULL) ctx->gbm.surface_destroy(ctx->gbm_surf);
    if (ctx->gbm.device_destroy != NULL && ctx->gbm_dev != NULL) ctx->gbm.device_destroy(ctx->gbm_dev);
    if (ctx->lib_drm != NULL) dlclose(ctx->lib_drm);
    if (ctx->lib_gles2 != NULL) dlclose(ctx->lib_gles2);
    if (ctx->lib_egl != NULL) dlclose(ctx->lib_egl);
    if (ctx->lib_gbm != NULL) dlclose(ctx->lib_gbm);
    free(ctx);
}
sp16_hw_gles2_t *sp16_hw_gles2_open(
    sp16_hw_display_t *disp, uint32_t width, uint32_t height,
    const uint8_t *atlas_alpha, uint32_t atlas_w, uint32_t atlas_h)
{
    static const char *const vs_common =
        "attribute vec2 a_pos; attribute vec2 a_uv; attribute vec4 a_color;\n"
        "varying vec2 v_uv; varying vec4 v_color;\n"
        "void main(){ gl_Position=vec4(a_pos,0.0,1.0);"
        " v_uv=a_uv; v_color=a_color; }\n";
    static const char *const fs_color =
        "precision mediump float; varying vec4 v_color; void main(){ gl_FragColor=v_color; }\n";
    static const char *const fs_atlas =
        "precision mediump float; uniform sampler2D u_atlas; varying vec2 v_uv; varying vec4 v_color;"
        " void main(){ float a=texture2D(u_atlas,v_uv).a; gl_FragColor=vec4(v_color.rgb,v_color.a*a); }\n";
    const EGLint cfg_attribs[] = {
        SP16_EGL_SURFACE_TYPE, SP16_EGL_WINDOW_BIT, SP16_EGL_RENDERABLE_TYPE,
        SP16_EGL_OPENGL_ES2_BIT, SP16_EGL_RED_SIZE, 8, SP16_EGL_GREEN_SIZE, 8,
        SP16_EGL_BLUE_SIZE, 8, SP16_EGL_ALPHA_SIZE, 0, SP16_EGL_DEPTH_SIZE, 0, SP16_EGL_NONE };
    const EGLint ctx_attribs[] = { SP16_EGL_CONTEXT_CLIENT_VERSION, 2, SP16_EGL_NONE };
    sp16_hw_gles2_t *ctx;
    EGLint major = 0, minor = 0, num_cfg = 0;
    uint8_t zero_pixel = 0u;
    uint32_t up_w = atlas_w, up_h = atlas_h;
    const uint8_t *up_pixels = atlas_alpha;
    if (disp == NULL || width == 0u || height == 0u) {
        fprintf(stderr, "sp16_hw_gles2_open: invalid args (disp=%p width=%u height=%u)\n",
            (const void *)disp, width, height);
        return NULL;
    }
    if (atlas_alpha != NULL && (atlas_w == 0u || atlas_h == 0u)) {
        fprintf(stderr, "sp16_hw_gles2_open: invalid atlas dimensions %ux%u\n", atlas_w, atlas_h);
        return NULL;
    }
    if (atlas_alpha == NULL) { up_w = 1u; up_h = 1u; up_pixels = &zero_pixel; }
    ctx = (sp16_hw_gles2_t *)calloc(1, sizeof(*ctx));
    if (ctx == NULL) {
        fprintf(stderr, "sp16_hw_gles2_open: calloc failed for presenter context\n");
        return NULL;
    }
    ctx->drm_fd = -1; ctx->width = width; ctx->height = height;
    if (sp16_hw_display_get_drm_target(disp, &ctx->drm_fd, &ctx->conn_id,
            &ctx->crtc_id, &ctx->mode, (uint32_t)sizeof(ctx->mode)) != 0) {
        fprintf(stderr, "sp16_hw_gles2_open: sp16_hw_display_get_drm_target failed\n");
        free(ctx);
        return NULL;
    }
    ctx->lib_gbm = dlopen("libgbm.so.1", RTLD_LAZY | RTLD_LOCAL);
    ctx->lib_egl = dlopen("libEGL.so.1", RTLD_LAZY | RTLD_LOCAL);
    ctx->lib_gles2 = dlopen("libGLESv2.so.2", RTLD_LAZY | RTLD_LOCAL);
    ctx->lib_drm = dlopen("libdrm.so.2", RTLD_LAZY | RTLD_LOCAL);
    if (ctx->lib_gbm == NULL || ctx->lib_egl == NULL ||
        ctx->lib_gles2 == NULL || ctx->lib_drm == NULL) {
        fprintf(stderr, "sp16_hw_gles2_open: dlopen failed (gbm=%s egl=%s gles2=%s drm=%s)\n",
            ctx->lib_gbm != NULL ? "ok" : "fail", ctx->lib_egl != NULL ? "ok" : "fail",
            ctx->lib_gles2 != NULL ? "ok" : "fail", ctx->lib_drm != NULL ? "ok" : "fail");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
#define SP16_LOAD(lib, field, name) \
    if (!SP16_SYM((lib), (field), (name))) { \
        fprintf(stderr, "sp16_hw_gles2_open: missing symbol %s\n", (name)); \
        sp16_gles2_teardown(ctx); \
        return NULL; \
    }
    SP16_LOAD(ctx->lib_gbm, ctx->gbm.create_device, "gbm_create_device"); SP16_LOAD(ctx->lib_gbm, ctx->gbm.device_destroy, "gbm_device_destroy");
    SP16_LOAD(ctx->lib_gbm, ctx->gbm.surface_create, "gbm_surface_create"); SP16_LOAD(ctx->lib_gbm, ctx->gbm.surface_destroy, "gbm_surface_destroy");
    SP16_LOAD(ctx->lib_gbm, ctx->gbm.lock_front, "gbm_surface_lock_front_buffer"); SP16_LOAD(ctx->lib_gbm, ctx->gbm.release_buffer, "gbm_surface_release_buffer");
    SP16_LOAD(ctx->lib_gbm, ctx->gbm.bo_get_handle, "gbm_bo_get_handle"); SP16_LOAD(ctx->lib_gbm, ctx->gbm.bo_get_stride, "gbm_bo_get_stride");
    SP16_LOAD(ctx->lib_egl, ctx->egl.get_display, "eglGetDisplay");
    SP16_LOAD(ctx->lib_egl, ctx->egl.initialize, "eglInitialize"); SP16_LOAD(ctx->lib_egl, ctx->egl.terminate, "eglTerminate");
    SP16_LOAD(ctx->lib_egl, ctx->egl.bind_api, "eglBindAPI"); SP16_LOAD(ctx->lib_egl, ctx->egl.choose_config, "eglChooseConfig");
    SP16_LOAD(ctx->lib_egl, ctx->egl.create_context, "eglCreateContext"); SP16_LOAD(ctx->lib_egl, ctx->egl.destroy_context, "eglDestroyContext");
    SP16_LOAD(ctx->lib_egl, ctx->egl.create_window_surface, "eglCreateWindowSurface"); SP16_LOAD(ctx->lib_egl, ctx->egl.destroy_surface, "eglDestroySurface");
    SP16_LOAD(ctx->lib_egl, ctx->egl.make_current, "eglMakeCurrent"); SP16_LOAD(ctx->lib_egl, ctx->egl.swap_interval, "eglSwapInterval");
    SP16_LOAD(ctx->lib_egl, ctx->egl.swap_buffers, "eglSwapBuffers"); SP16_LOAD(ctx->lib_egl, ctx->egl.get_proc_address, "eglGetProcAddress");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.create_shader, "glCreateShader"); SP16_LOAD(ctx->lib_gles2, ctx->gl.shader_source, "glShaderSource");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.compile_shader, "glCompileShader"); SP16_LOAD(ctx->lib_gles2, ctx->gl.get_shader_iv, "glGetShaderiv");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.create_program, "glCreateProgram"); SP16_LOAD(ctx->lib_gles2, ctx->gl.attach_shader, "glAttachShader");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.link_program, "glLinkProgram"); SP16_LOAD(ctx->lib_gles2, ctx->gl.get_program_iv, "glGetProgramiv");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.delete_shader, "glDeleteShader"); SP16_LOAD(ctx->lib_gles2, ctx->gl.delete_program, "glDeleteProgram");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.get_attrib_location, "glGetAttribLocation"); SP16_LOAD(ctx->lib_gles2, ctx->gl.get_uniform_location, "glGetUniformLocation");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.use_program, "glUseProgram"); SP16_LOAD(ctx->lib_gles2, ctx->gl.uniform_1i, "glUniform1i");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.uniform_2f, "glUniform2f"); SP16_LOAD(ctx->lib_gles2, ctx->gl.gen_buffers, "glGenBuffers");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.delete_buffers, "glDeleteBuffers"); SP16_LOAD(ctx->lib_gles2, ctx->gl.bind_buffer, "glBindBuffer");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.buffer_data, "glBufferData"); SP16_LOAD(ctx->lib_gles2, ctx->gl.enable_attrib, "glEnableVertexAttribArray");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.vertex_attrib_ptr, "glVertexAttribPointer"); SP16_LOAD(ctx->lib_gles2, ctx->gl.draw_arrays, "glDrawArrays");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.viewport, "glViewport"); SP16_LOAD(ctx->lib_gles2, ctx->gl.clear_color, "glClearColor");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.clear, "glClear"); SP16_LOAD(ctx->lib_gles2, ctx->gl.enable, "glEnable");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.disable, "glDisable"); SP16_LOAD(ctx->lib_gles2, ctx->gl.scissor, "glScissor");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.gen_textures, "glGenTextures"); SP16_LOAD(ctx->lib_gles2, ctx->gl.delete_textures, "glDeleteTextures");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.active_texture, "glActiveTexture"); SP16_LOAD(ctx->lib_gles2, ctx->gl.bind_texture, "glBindTexture");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.tex_parameter_i, "glTexParameteri"); SP16_LOAD(ctx->lib_gles2, ctx->gl.tex_image_2d, "glTexImage2D");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.pixel_store_i, "glPixelStorei"); SP16_LOAD(ctx->lib_gles2, ctx->gl.read_pixels, "glReadPixels");
    SP16_LOAD(ctx->lib_gles2, ctx->gl.blend_func, "glBlendFunc");
    SP16_LOAD(ctx->lib_drm, ctx->drm.add_fb, "drmModeAddFB"); SP16_LOAD(ctx->lib_drm, ctx->drm.rm_fb, "drmModeRmFB");
    SP16_LOAD(ctx->lib_drm, ctx->drm.set_crtc, "drmModeSetCrtc"); SP16_LOAD(ctx->lib_drm, ctx->drm.page_flip, "drmModePageFlip");
#undef SP16_LOAD
    /* EGL extension, NOT a libEGL export: resolve through eglGetProcAddress (optional). */
    (void)sp16_gles2_bind_proc(ctx->egl.get_proc_address("eglGetPlatformDisplayEXT"),
        &ctx->egl.get_platform_display_ext, sizeof(ctx->egl.get_platform_display_ext));
    ctx->gbm_dev = (gbm_device *)ctx->gbm.create_device(ctx->drm_fd);
    if (ctx->gbm_dev == NULL) {
        fprintf(stderr, "sp16_hw_gles2_open: gbm_create_device failed (drm_fd=%d)\n", ctx->drm_fd);
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    ctx->gbm_surf = ctx->gbm.surface_create(
        ctx->gbm_dev, width, height, SP16_GBM_FORMAT_XRGB8888, SP16_GBM_FLAGS);
    if (ctx->gbm_surf == NULL) {
        fprintf(stderr, "sp16_hw_gles2_open: gbm_surface_create failed (%ux%u)\n", width, height);
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    if (ctx->egl.get_platform_display_ext != NULL) {
        ctx->egl_disp = ctx->egl.get_platform_display_ext(
            SP16_EGL_PLATFORM_GBM_KHR, ctx->gbm_dev, NULL);
    }
    if (ctx->egl_disp == NULL) {
        ctx->egl_disp = ctx->egl.get_display((EGLNativeDisplayType)ctx->gbm_dev);
    }
    if (ctx->egl_disp == NULL) {
        fprintf(stderr, "sp16_hw_gles2_open: failed to obtain EGLDisplay from EGL platform/GBM\n");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    if (!ctx->egl.initialize(ctx->egl_disp, &major, &minor)) {
        fprintf(stderr, "sp16_hw_gles2_open: eglInitialize failed\n");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    if (!ctx->egl.bind_api(SP16_EGL_OPENGL_ES_API)) {
        fprintf(stderr, "sp16_hw_gles2_open: eglBindAPI(EGL_OPENGL_ES_API) failed\n");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    if (!ctx->egl.choose_config(ctx->egl_disp, cfg_attribs, &ctx->egl_cfg, 1, &num_cfg) || num_cfg < 1) {
        fprintf(stderr, "sp16_hw_gles2_open: eglChooseConfig failed (num_cfg=%d)\n", num_cfg);
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    ctx->egl_ctx = ctx->egl.create_context(ctx->egl_disp, ctx->egl_cfg, NULL, ctx_attribs);
    if (ctx->egl_ctx == NULL) {
        fprintf(stderr, "sp16_hw_gles2_open: eglCreateContext failed\n");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    ctx->egl_surf = ctx->egl.create_window_surface(ctx->egl_disp, ctx->egl_cfg,
        (EGLNativeWindowType)ctx->gbm_surf, NULL);
    if (ctx->egl_surf == NULL) {
        fprintf(stderr, "sp16_hw_gles2_open: eglCreateWindowSurface failed\n");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    if (!ctx->egl.make_current(ctx->egl_disp, ctx->egl_surf, ctx->egl_surf, ctx->egl_ctx)) {
        fprintf(stderr, "sp16_hw_gles2_open: eglMakeCurrent failed\n");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    (void)ctx->egl.swap_interval(ctx->egl_disp, 1);
    (void)sp16_gles2_bind_proc(ctx->egl.get_proc_address("eglSwapBuffersWithDamageKHR"),
        &ctx->egl.swap_buffers_damage, sizeof(ctx->egl.swap_buffers_damage));
    ctx->programs[0] = sp16_gles2_build_program(ctx, vs_common, fs_color,
        &ctx->loc_atlas[0], &ctx->loc_pos[0], &ctx->loc_uv[0], &ctx->loc_col[0]);
    ctx->programs[1] = sp16_gles2_build_program(ctx, vs_common, fs_atlas,
        &ctx->loc_atlas[1], &ctx->loc_pos[1], &ctx->loc_uv[1], &ctx->loc_col[1]);
    if (ctx->programs[0] == 0u || ctx->programs[1] == 0u || ctx->loc_atlas[1] < 0) {
        fprintf(stderr, "sp16_hw_gles2_open: shader program build failed (color=%u atlas=%u)\n",
            ctx->programs[0], ctx->programs[1]);
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    ctx->gl.gen_textures(1, &ctx->atlas_tex);
    if (ctx->atlas_tex == 0u) {
        fprintf(stderr, "sp16_hw_gles2_open: glGenTextures failed for glyph atlas\n");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    ctx->gl.active_texture(SP16_GL_TEXTURE0);
    ctx->gl.bind_texture(SP16_GL_TEXTURE_2D, ctx->atlas_tex);
    ctx->gl.tex_parameter_i(SP16_GL_TEXTURE_2D, SP16_GL_TEXTURE_MIN_FILTER, SP16_GL_LINEAR);
    ctx->gl.tex_parameter_i(SP16_GL_TEXTURE_2D, SP16_GL_TEXTURE_MAG_FILTER, SP16_GL_LINEAR);
    ctx->gl.tex_parameter_i(SP16_GL_TEXTURE_2D, SP16_GL_TEXTURE_WRAP_S, SP16_GL_CLAMP_TO_EDGE);
    ctx->gl.tex_parameter_i(SP16_GL_TEXTURE_2D, SP16_GL_TEXTURE_WRAP_T, SP16_GL_CLAMP_TO_EDGE);
    ctx->gl.pixel_store_i(SP16_GL_UNPACK_ALIGNMENT, 1);
    ctx->gl.tex_image_2d(SP16_GL_TEXTURE_2D, 0, SP16_GL_ALPHA, (GLsizei)up_w,
        (GLsizei)up_h, 0, SP16_GL_ALPHA, SP16_GL_UNSIGNED_BYTE, up_pixels);
    ctx->gl.gen_buffers(3, ctx->vbos);
    if (ctx->vbos[0] == 0u || ctx->vbos[1] == 0u || ctx->vbos[2] == 0u) {
        fprintf(stderr, "sp16_hw_gles2_open: glGenBuffers failed for VBO ring\n");
        sp16_gles2_teardown(ctx);
        return NULL;
    }
    return ctx;
}
static int32_t sp16_gles2_wait_flip(int drm_fd, uint64_t deadline_ms)
{
    for (;;) {
        struct pollfd pfd; uint64_t now = sp16_gles2_now_ms();
        uint8_t evbuf[64]; uint32_t ev_type = 0u; ssize_t nread;
        if (now >= deadline_ms) return 0;
        pfd.fd = drm_fd; pfd.events = POLLIN; pfd.revents = 0;
        if (poll(&pfd, 1, (int)(deadline_ms - now)) <= 0) return 0;
        nread = read(drm_fd, evbuf, sizeof(evbuf));
        if (nread < 8) return 0;
        memcpy(&ev_type, evbuf, sizeof(ev_type));
        if (ev_type == SP16_DRM_EVENT_FLIP_COMPLETE) return 1;
    }
}
static uint32_t sp16_gles2_get_fb_id(sp16_hw_gles2_t *ctx, gbm_bo *bo)
{
    gbm_bo_handle handle = ctx->gbm.bo_get_handle(bo);
    uint32_t stride = ctx->gbm.bo_get_stride(bo), fb_id = 0u;
    for (uint32_t i = 0u; i < ctx->fb_count; ++i) {
        if (ctx->fb_bo[i] == bo) return ctx->fb_id[i];
    }
    if (ctx->fb_count >= SP16_FB_CACHE_MAX) return 0u;
    if (ctx->drm.add_fb(ctx->drm_fd, ctx->width, ctx->height, 24u, 32u, stride,
            handle.u32, &fb_id) != 0 || fb_id == 0u) return 0u;
    ctx->fb_bo[ctx->fb_count] = bo; ctx->fb_id[ctx->fb_count] = fb_id; ctx->fb_count++;
    return fb_id;
}
sp16_hal_status_t sp16_hw_gles2_present(
    sp16_hw_gles2_t *ctx, const float *vertices_xyuvrgba, uint32_t vertex_count,
    const sp16_gles2_draw_run_t *runs, uint32_t run_count,
    const int32_t *damage_rects_xywh, uint32_t damage_count, uint32_t vbo_slot)
{
    uint32_t active_prog = 2u; gbm_bo *bo; uint32_t fb_id;
    if (ctx == NULL || vertices_xyuvrgba == NULL || vertex_count == 0u ||
        runs == NULL || run_count == 0u) return SP16_HAL_ERR_INVALID_ARG;
    if (damage_count > 0u && damage_rects_xywh == NULL) return SP16_HAL_ERR_INVALID_ARG;
    ctx->gl.viewport(0, 0, (GLsizei)ctx->width, (GLsizei)ctx->height);
    if (damage_count == 0u) {
        ctx->gl.clear_color(0.0f, 0.0f, 0.0f, 1.0f);
        ctx->gl.clear(SP16_GL_COLOR_BUFFER_BIT);
    }
    ctx->gl.bind_buffer(SP16_GL_ARRAY_BUFFER, ctx->vbos[vbo_slot % 3u]);
    ctx->gl.buffer_data(SP16_GL_ARRAY_BUFFER,
        (GLsizeiptr)((size_t)vertex_count * 8u * sizeof(float)),
        vertices_xyuvrgba, SP16_GL_DYNAMIC_DRAW);
    ctx->gl.enable(SP16_GL_BLEND);
    ctx->gl.blend_func(SP16_GL_SRC_ALPHA, SP16_GL_ONE_MINUS_SRC_ALPHA);
    for (uint32_t i = 0u; i < run_count; ++i) {
        const sp16_gles2_draw_run_t *run = &runs[i];
        uint32_t pipe = (run->pipeline == 1u) ? 1u : 0u;
        uint32_t stride = 8u * (uint32_t)sizeof(float);
        if (run->vertex_count == 0u) continue;
        if (pipe != active_prog) {
            active_prog = pipe;
            ctx->gl.use_program(ctx->programs[pipe]);
            if (pipe == 1u) ctx->gl.uniform_1i(ctx->loc_atlas[pipe], 0);
            ctx->gl.enable_attrib((GLuint)ctx->loc_pos[pipe]);
            ctx->gl.enable_attrib((GLuint)ctx->loc_uv[pipe]);
            ctx->gl.enable_attrib((GLuint)ctx->loc_col[pipe]);
            ctx->gl.vertex_attrib_ptr((GLuint)ctx->loc_pos[pipe], 2, SP16_GL_FLOAT, 0,
                (GLsizei)stride, (const void *)(uintptr_t)0u);
            ctx->gl.vertex_attrib_ptr((GLuint)ctx->loc_uv[pipe], 2, SP16_GL_FLOAT, 0,
                (GLsizei)stride, (const void *)(uintptr_t)(2u * sizeof(float)));
            ctx->gl.vertex_attrib_ptr((GLuint)ctx->loc_col[pipe], 4, SP16_GL_FLOAT, 0,
                (GLsizei)stride, (const void *)(uintptr_t)(4u * sizeof(float)));
        }
        if (run->has_scissor != 0u) {
            int32_t sx = run->scissor_x, sy = run->scissor_y;
            int32_t sw = run->scissor_w, sh = run->scissor_h, gl_y;
            if (sx < 0) { sw += sx; sx = 0; }
            if (sy < 0) { sh += sy; sy = 0; }
            if (sw < 0) sw = 0;
            if (sh < 0) sh = 0;
            gl_y = (int32_t)ctx->height - (sy + sh);
            if (gl_y < 0) { sh += gl_y; gl_y = 0; }
            if (gl_y + sh > (int32_t)ctx->height) sh = (int32_t)ctx->height - gl_y;
            ctx->gl.enable(SP16_GL_SCISSOR_TEST); ctx->gl.scissor(sx, gl_y, sw, sh);
        } else {
            ctx->gl.disable(SP16_GL_SCISSOR_TEST);
        }
        ctx->gl.draw_arrays(SP16_GL_TRIANGLES, (GLint)run->first_vertex, (GLsizei)run->vertex_count);
    }
    ctx->gl.disable(SP16_GL_SCISSOR_TEST);
    if (damage_count > 0u && damage_count <= SP16_DAMAGE_MAX && ctx->egl.swap_buffers_damage != NULL) {
        EGLint dmg[SP16_DAMAGE_MAX * 4u];
        for (uint32_t i = 0u; i < damage_count * 4u; ++i) dmg[i] = damage_rects_xywh[i];
        if (!ctx->egl.swap_buffers_damage(ctx->egl_disp, ctx->egl_surf, dmg, (EGLint)damage_count)) {
            return SP16_HAL_ERR_SYS;
        }
    } else if (!ctx->egl.swap_buffers(ctx->egl_disp, ctx->egl_surf)) {
        return SP16_HAL_ERR_SYS;
    }
    bo = ctx->gbm.lock_front(ctx->gbm_surf);
    if (bo == NULL) return SP16_HAL_ERR_SYS;
    fb_id = sp16_gles2_get_fb_id(ctx, bo);
    if (fb_id == 0u) { ctx->gbm.release_buffer(ctx->gbm_surf, bo); return SP16_HAL_ERR_SYS; }
    if (ctx->crtc_set == 0u) {
        if (ctx->drm.set_crtc(ctx->drm_fd, ctx->crtc_id, fb_id, 0u, 0u,
                &ctx->conn_id, 1, &ctx->mode) != 0) {
            ctx->gbm.release_buffer(ctx->gbm_surf, bo); return SP16_HAL_ERR_SYS;
        }
        ctx->crtc_set = 1u;
    } else if (ctx->drm.page_flip(ctx->drm_fd, ctx->crtc_id, fb_id,
                   SP16_DRM_PAGE_FLIP_EVENT, (void *)ctx) != 0) {
        if (ctx->drm.set_crtc(ctx->drm_fd, ctx->crtc_id, fb_id, 0u, 0u,
                &ctx->conn_id, 1, &ctx->mode) != 0) {
            ctx->gbm.release_buffer(ctx->gbm_surf, bo); return SP16_HAL_ERR_SYS;
        }
    } else {
        (void)sp16_gles2_wait_flip(ctx->drm_fd,
            sp16_gles2_now_ms() + (uint64_t)SP16_DRM_FLIP_TIMEOUT_MS);
    }
    if (ctx->prev_bo != NULL && ctx->prev_bo != bo) {
        ctx->gbm.release_buffer(ctx->gbm_surf, ctx->prev_bo);
    }
    ctx->prev_bo = bo;
    return SP16_HAL_OK;
}
sp16_hal_status_t sp16_hw_gles2_read_rgba8888(
    sp16_hw_gles2_t *ctx, uint8_t *out_rgba, uint32_t byte_len)
{
    uint64_t need; size_t row_bytes;
    if (ctx == NULL || out_rgba == NULL) return SP16_HAL_ERR_INVALID_ARG;
    need = (uint64_t)ctx->width * (uint64_t)ctx->height * 4u;
    if ((uint64_t)byte_len < need) return SP16_HAL_ERR_INVALID_ARG;
    row_bytes = (size_t)ctx->width * 4u;
    ctx->gl.pixel_store_i(SP16_GL_PACK_ALIGNMENT, 1);
    for (uint32_t y = 0u; y < ctx->height; ++y) {
        uint8_t *dst = out_rgba + (size_t)(ctx->height - 1u - y) * row_bytes;
        ctx->gl.read_pixels(0, (GLint)y, (GLsizei)ctx->width, 1,
            SP16_GL_RGBA, SP16_GL_UNSIGNED_BYTE, dst);
    }
    return SP16_HAL_OK;
}
void sp16_hw_gles2_close(sp16_hw_gles2_t *ctx) { sp16_gles2_teardown(ctx); }
#else /* !__linux__ */
struct sp16_hw_gles2 { int unused; };
sp16_hw_gles2_t *sp16_hw_gles2_open(
    sp16_hw_display_t *disp, uint32_t width, uint32_t height,
    const uint8_t *atlas_alpha, uint32_t atlas_w, uint32_t atlas_h)
{
    (void)disp; (void)width; (void)height;
    (void)atlas_alpha; (void)atlas_w; (void)atlas_h;
    return NULL;
}
sp16_hal_status_t sp16_hw_gles2_present(
    sp16_hw_gles2_t *ctx, const float *vertices_xyuvrgba, uint32_t vertex_count,
    const sp16_gles2_draw_run_t *runs, uint32_t run_count,
    const int32_t *damage_rects_xywh, uint32_t damage_count, uint32_t vbo_slot)
{
    (void)ctx; (void)vertices_xyuvrgba; (void)vertex_count; (void)runs;
    (void)run_count; (void)damage_rects_xywh; (void)damage_count; (void)vbo_slot;
    return SP16_HAL_ERR_UNAVAILABLE;
}
sp16_hal_status_t sp16_hw_gles2_read_rgba8888(
    sp16_hw_gles2_t *ctx, uint8_t *out_rgba, uint32_t byte_len)
{
    (void)ctx; (void)out_rgba; (void)byte_len;
    return SP16_HAL_ERR_UNAVAILABLE;
}
void sp16_hw_gles2_close(sp16_hw_gles2_t *ctx) { (void)ctx; }
#endif /* __linux__ */
