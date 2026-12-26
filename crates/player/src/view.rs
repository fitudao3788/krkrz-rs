//! 画像を GPU でウィンドウの大きさに合わせて表示する。

use std::sync::Arc;

use krkrz_core::platform::{Frame, Picture};
use wgpu::*;
use winit::window::Window;

use crate::placement::Placement;

const PICTURE_FORMAT: TextureFormat = TextureFormat::Bgra8Unorm;

pub struct View {
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    device: Device,
    queue: Queue,
    pipelines: Pipelines,
    game: Option<Loaded>,
    bar: Option<Loaded>,
    overlay: Option<Loaded>,
}

/// 画像の種類ごとの描き方。
struct Pipelines {
    layout: BindGroupLayout,
    sampler: Sampler,
    /// 同じ大きさか、縮めて描く。
    plain: RenderPipeline,
    /// 輪郭を滑らかにしながら拡大する。
    enlarging: RenderPipeline,
    /// 画素の形を残したまま拡大する。
    magnifying: RenderPipeline,
    /// 透明な部分を残して重ねる。
    overlay: RenderPipeline,
}

impl Pipelines {
    fn new(device: &Device, format: TextureFormat) -> Self {
        let shader = device.create_shader_module(include_wgsl!("view.wgsl"));
        let entry = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(
                    0,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(1, BindingType::Sampler(SamplerBindingType::Filtering)),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let pipeline = |entry_point: &str, blend: Option<BlendState>| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: None,
                layout: Some(&pipeline_layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: None,
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: PrimitiveState {
                    topology: PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format,
                        blend,
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            plain: pipeline("paint", None),
            enlarging: pipeline("enlarge", None),
            magnifying: pipeline("magnify", None),
            overlay: pipeline("overlay", Some(BlendState::ALPHA_BLENDING)),
            sampler: device.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            layout,
        }
    }
}

/// GPU に置いた画像。
#[derive(Clone)]
struct Loaded {
    texture: Texture,
    binding: BindGroup,
    /// 置いた画素。同じなら、送り直さない。
    pixels: Option<Arc<Vec<u32>>>,
}

fn connect(window: &Arc<Window>) -> Result<(Surface<'static>, Adapter), String> {
    let mut reason = "使える GPU がありません".to_string();
    for backends in [Backends::DX12 | Backends::METAL, Backends::VULKAN | Backends::GL] {
        let instance = Instance::new(InstanceDescriptor {
            backends,
            ..InstanceDescriptor::new_without_display_handle()
        });
        let surface = match instance.create_surface(window.clone()) {
            Ok(surface) => surface,
            Err(error) => {
                reason = error.to_string();
                continue;
            }
        };
        let request = RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        };
        match pollster::block_on(instance.request_adapter(&request)) {
            Ok(adapter) => return Ok((surface, adapter)),
            Err(error) => reason = error.to_string(),
        }
    }
    Err(reason)
}

impl View {
    pub fn new(window: &Arc<Window>) -> Result<Self, String> {
        let (surface, adapter) = connect(window)?;
        let required_limits = Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        let descriptor = DeviceDescriptor {
            required_limits,
            memory_hints: MemoryHints::MemoryUsage,
            ..Default::default()
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&descriptor)).map_err(|error| error.to_string())?;
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("ウィンドウに描画できません")?;
        // 原作と同じく、明るさの補正をせずに混ぜる。
        let formats = surface.get_capabilities(&adapter).formats;
        if let Some(plain) = formats
            .iter()
            .find(|format| format.remove_srgb_suffix() == **format)
        {
            config.format = *plain;
        }
        config.present_mode = PresentMode::Fifo;
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);

        let pipelines = Pipelines::new(&device, config.format);
        Ok(Self {
            surface,
            config,
            device,
            queue,
            pipelines,
            game: None,
            bar: None,
            overlay: None,
        })
    }

    /// 次に表示する画像を送る。
    pub fn upload(&mut self, frame: &Frame) {
        let game = self.game.take();
        self.game = self.write(game, &frame.game);
        let bar = self.bar.take();
        self.bar = frame.bar.as_ref().and_then(|picture| self.write(bar, picture));
        let overlay = self.overlay.take();
        self.overlay = frame
            .overlay
            .as_ref()
            .and_then(|picture| self.write(overlay, picture));
    }

    /// `loaded` を使い回して、画像を GPU に置く。
    fn write(&self, loaded: Option<Loaded>, picture: &Picture) -> Option<Loaded> {
        let size = Extent3d {
            width: picture.width as u32,
            height: picture.height as u32,
            depth_or_array_layers: 1,
        };
        if size.width == 0 || size.height == 0 {
            return loaded;
        }
        let mut loaded = loaded
            .filter(|loaded| loaded.texture.size() == size)
            .unwrap_or_else(|| self.prepare(size));
        if loaded
            .pixels
            .as_ref()
            .is_some_and(|pixels| Arc::ptr_eq(pixels, &picture.pixels))
        {
            return Some(loaded);
        }
        let layout = TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width * 4),
            rows_per_image: None,
        };
        self.queue.write_texture(
            loaded.texture.as_image_copy(),
            bytemuck::cast_slice(&picture.pixels),
            layout,
            size,
        );
        loaded.pixels = Some(picture.pixels.clone());
        Some(loaded)
    }

    fn prepare(&self, size: Extent3d) -> Loaded {
        let texture = self.device.create_texture(&TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: PICTURE_FORMAT,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        let binding = self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &self.pipelines.layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.pipelines.sampler),
                },
            ],
        });
        Loaded {
            texture,
            binding,
            pixels: None,
        }
    }

    /// 送った画像を表示する。ウィンドウの用意ができていなければ `false`。
    pub fn draw(&mut self, window: &Window, placement: Placement, is_smooth: bool) -> Result<bool, String> {
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(true);
        }
        if (self.config.width, self.config.height) != (size.width, size.height) {
            (self.config.width, self.config.height) = (size.width, size.height);
            self.surface.configure(&self.device, &self.config);
        }
        let mut current = self.surface.get_current_texture();
        if matches!(
            current,
            CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost
        ) {
            self.surface.configure(&self.device, &self.config);
            current = self.surface.get_current_texture();
        }
        let target = match current {
            CurrentSurfaceTexture::Success(target) | CurrentSurfaceTexture::Suboptimal(target) => target,
            CurrentSurfaceTexture::Timeout
            | CurrentSurfaceTexture::Occluded
            | CurrentSurfaceTexture::Outdated => return Ok(false),
            CurrentSurfaceTexture::Lost | CurrentSurfaceTexture::Validation => {
                return Err("ウィンドウに描画できなくなりました".into());
            }
        };
        let view = target.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let Some(game) = &self.game {
                let Placement {
                    left,
                    top,
                    width,
                    height,
                    ..
                } = placement;
                let is_enlarged = width > f64::from(game.texture.width()) + 0.5;
                let game_pipeline = match (is_enlarged, is_smooth) {
                    (true, true) => &self.pipelines.enlarging,
                    (true, false) => &self.pipelines.magnifying,
                    (false, _) => &self.pipelines.plain,
                };
                // メニューは、画像の見えている部分に合わせる。
                let bar_height = self.bar.as_ref().map_or(0, |bar| bar.texture.height());
                let visible = (left.max(0.0), top.max(f64::from(bar_height)));
                let menu = |loaded: &Option<Loaded>, pipeline, above: u32| {
                    let loaded = loaded.clone()?;
                    let picture = loaded.texture.size();
                    let place = (visible.0, visible.1 - f64::from(above));
                    let area = (
                        place.0,
                        place.1,
                        f64::from(picture.width),
                        f64::from(picture.height),
                    );
                    Some((loaded, pipeline, area))
                };
                let bar = menu(&self.bar, &self.pipelines.plain, bar_height);
                let overlay = menu(&self.overlay, &self.pipelines.overlay, 0);
                let game = (game.clone(), game_pipeline, (left, top, width, height));
                for (loaded, pipeline, (left, top, width, height)) in
                    [game].into_iter().chain(bar).chain(overlay)
                {
                    if width < 1.0 || height < 1.0 {
                        continue;
                    }
                    pass.set_pipeline(pipeline);
                    pass.set_viewport(left as f32, top as f32, width as f32, height as f32, 0.0, 1.0);
                    pass.set_bind_group(0, &loaded.binding, &[]);
                    pass.draw(0..4, 0..1);
                }
            }
        }
        self.queue.submit([encoder.finish()]);
        window.pre_present_notify();
        self.queue.present(target);
        Ok(true)
    }
}
