//! OpenGL drawing of the 3D view, with a depth buffer. It draws a mesh rebuilt every frame
//! (the board and the simple shapes) and the part models, uploaded once and then reused.

use crate::models3d::{Model, Vertex};
use eframe::glow::{self, HasContext};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// How to project the world on the view.
#[derive(Clone, Copy)]
pub struct View {
    /// Camera rotation, column major.
    pub rotation: [f32; 9],
    pub center: [f32; 3],
    /// Distance from the eye to the centre, and half the depth of what is shown.
    pub dist: f32,
    pub radius: f32,
    /// Focal length and pan, in points; size of the view, in points.
    pub focal: f32,
    pub pan: [f32; 2],
    pub size: [f32; 2],
    pub light: [f32; 3],
}

/// One placed model: its mesh and the transform from model to world (column major).
pub struct Instance {
    pub model: Arc<Model>,
    pub transform: [f32; 16],
}

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
const STRIDE: i32 = 28;

const VERTEX_SHADER: &str = r#"
#ifdef NEW_SHADER_INTERFACE
    #define ATTRIBUTE in
    #define VARYING out
#else
    #define ATTRIBUTE attribute
    #define VARYING varying
#endif
ATTRIBUTE vec3 a_pos;
ATTRIBUTE vec3 a_normal;
ATTRIBUTE vec4 a_color;
VARYING vec3 v_normal;
VARYING vec3 v_color;
uniform mat4 u_model;
uniform mat3 u_rotation;
uniform vec3 u_center;
uniform vec2 u_scale;
uniform vec2 u_pan;
uniform vec3 u_depth; // eye distance, near, far
void main() {
    vec3 world = (u_model * vec4(a_pos, 1.0)).xyz;
    vec3 r = u_rotation * (world - u_center);
    float w = u_depth.x - r.z;
    float n = u_depth.y;
    float f = u_depth.z;
    float z = ((f + n) * w - 2.0 * f * n) / (f - n);
    gl_Position = vec4(r.xy * u_scale + u_pan * w, z, w);
    v_normal = u_rotation * mat3(u_model[0].xyz, u_model[1].xyz, u_model[2].xyz) * a_normal;
    v_color = a_color.rgb;
}
"#;

const FRAGMENT_SHADER: &str = r#"
#ifdef GL_ES
    precision mediump float;
#endif
#ifdef NEW_SHADER_INTERFACE
    #define VARYING in
    out vec4 f_color;
    #define COLOR f_color
#else
    #define VARYING varying
    #define COLOR gl_FragColor
#endif
VARYING vec3 v_normal;
VARYING vec3 v_color;
uniform vec3 u_light;
void main() {
    vec3 n = normalize(v_normal);
    // Light both sides: some library models have faces wound the other way.
    if (n.z < 0.0) n = -n;
    float shade = 0.38 + 0.62 * max(dot(n, u_light), 0.0);
    COLOR = vec4(min(v_color * shade, vec3(1.0)), 1.0);
}
"#;

struct Gpu {
    program: glow::Program,
    vao: Option<glow::VertexArray>,
    scene: glow::Buffer,
    /// Uploaded models, keyed by their address; the `Arc` keeps that address taken.
    models: HashMap<usize, (Arc<Model>, glow::Buffer)>,
}

/// GPU objects, created at the first frame.
#[derive(Default)]
pub struct Renderer {
    gpu: Option<Result<Gpu, String>>,
}

pub type Shared = Arc<Mutex<Renderer>>;

fn bytes(v: &[Vertex]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * STRIDE as usize);
    for x in v {
        x.pos.iter().chain(&x.normal).for_each(|f| out.extend_from_slice(&f.to_ne_bytes()));
        out.extend_from_slice(&x.color);
    }
    out
}

unsafe fn create(gl: &glow::Context) -> Result<Gpu, String> {
    let version = eframe::egui_glow::ShaderVersion::get(gl);
    let header = format!(
        "{}\n{}",
        version.version_declaration(),
        if version.is_new_shader_interface() { "#define NEW_SHADER_INTERFACE\n" } else { "" }
    );
    let program = gl.create_program()?;
    let mut shaders = vec![];
    for (kind, source) in [(glow::VERTEX_SHADER, VERTEX_SHADER), (glow::FRAGMENT_SHADER, FRAGMENT_SHADER)] {
        let s = gl.create_shader(kind)?;
        gl.shader_source(s, &format!("{}{}", header, source));
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            return Err(gl.get_shader_info_log(s));
        }
        gl.attach_shader(program, s);
        shaders.push(s);
    }
    for (i, name) in ["a_pos", "a_normal", "a_color"].iter().enumerate() {
        gl.bind_attrib_location(program, i as u32, name);
    }
    gl.link_program(program);
    if !gl.get_program_link_status(program) {
        return Err(gl.get_program_info_log(program));
    }
    for s in shaders {
        gl.detach_shader(program, s);
        gl.delete_shader(s);
    }
    // Missing only on very old OpenGL, which doesn't need one.
    let vao = gl.create_vertex_array().ok();
    Ok(Gpu { program, vao, scene: gl.create_buffer()?, models: HashMap::new() })
}

unsafe fn draw_buffer(gl: &glow::Context, buffer: glow::Buffer, count: usize) {
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
    gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, STRIDE, 0);
    gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, STRIDE, 12);
    gl.vertex_attrib_pointer_f32(2, 4, glow::UNSIGNED_BYTE, true, STRIDE, 24);
    gl.draw_arrays(glow::TRIANGLES, 0, count as i32);
}

impl Renderer {
    /// Why nothing can be drawn, if the graphics card refused the shaders.
    pub fn error(&self) -> Option<&str> {
        self.gpu.as_ref().and_then(|g| g.as_ref().err()).map(String::as_str)
    }

    /// Draw inside the viewport and scissor rectangle that egui set up for the view.
    pub fn paint(&mut self, gl: &glow::Context, view: &View, scene: &[Vertex], instances: &[Instance]) {
        // SAFETY: called by egui with its OpenGL context current; every object used here was
        // created in that context, and the draw counts match the uploaded buffers.
        unsafe {
            let Ok(gpu) = self.gpu.get_or_insert_with(|| create(gl)) else { return };
            gl.enable(glow::SCISSOR_TEST);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.use_program(Some(gpu.program));
            gl.bind_vertex_array(gpu.vao);
            (0..3).for_each(|i| gl.enable_vertex_attrib_array(i));
            let at = |name: &str| gl.get_uniform_location(gpu.program, name);
            gl.uniform_matrix_3_f32_slice(at("u_rotation").as_ref(), false, &view.rotation);
            gl.uniform_3_f32_slice(at("u_center").as_ref(), &view.center);
            gl.uniform_2_f32(at("u_scale").as_ref(), 2.0 * view.focal / view.size[0], 2.0 * view.focal / view.size[1]);
            gl.uniform_2_f32(at("u_pan").as_ref(), 2.0 * view.pan[0] / view.size[0], -2.0 * view.pan[1] / view.size[1]);
            let near = (view.dist - view.radius).max(view.dist * 0.05);
            gl.uniform_3_f32(at("u_depth").as_ref(), view.dist, near, view.dist + view.radius);
            gl.uniform_3_f32_slice(at("u_light").as_ref(), &view.light);
            let model_at = at("u_model");

            gl.uniform_matrix_4_f32_slice(model_at.as_ref(), false, &IDENTITY);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(gpu.scene));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes(scene), glow::STREAM_DRAW);
            draw_buffer(gl, gpu.scene, scene.len());

            for i in instances {
                let key = Arc::as_ptr(&i.model) as usize;
                if !gpu.models.contains_key(&key) {
                    let Ok(b) = gl.create_buffer() else { continue };
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(b));
                    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes(&i.model.vertices), glow::STATIC_DRAW);
                    gpu.models.insert(key, (i.model.clone(), b));
                }
                let (model, buffer) = &gpu.models[&key];
                gl.uniform_matrix_4_f32_slice(model_at.as_ref(), false, &i.transform);
                draw_buffer(gl, *buffer, model.vertices.len());
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.disable(glow::DEPTH_TEST);
        }
    }
}
