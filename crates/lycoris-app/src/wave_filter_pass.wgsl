struct Capture { viewport:vec4<f32>, dimensions:vec4<f32>, mode:vec4<f32> }
@group(0) @binding(0) var source:texture_2d<f32>;
@group(0) @binding(1) var<uniform> capture:Capture;
@group(0) @binding(3) var copy_sampler:sampler;
@vertex fn capture_vertex(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32> {
    let p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));
    return vec4(p[i],0.,1.);
}
@fragment fn capture_fragment(@builtin(position) p:vec4<f32>)->@location(0) vec4<f32> {
    let uv=p.xy/capture.dimensions.xy;
    let pixel=vec2<i32>(floor(capture.viewport.xy+uv*capture.viewport.zw));
    var colour=textureLoad(source,clamp(pixel,vec2(0),vec2<i32>(textureDimensions(source))-vec2(1)),0);
    if capture.mode.x != 0. {
        colour=textureSampleLevel(source,copy_sampler,(capture.viewport.xy+uv*capture.viewport.zw)/capture.dimensions.zw,0.);
    }
    // A PSMCT16 framebuffer drops the low RGB bits.
    if capture.mode.x == 2. { return colour; }
    let rgb=floor(floor(colour.rgb*255.+0.5)/8.)*8./255.;
    // Texture alpha uses TA0=TA1=128,AEM1. Scene target alpha is GS/128,
    // so the stored16-bit alpha bit is set only at source alpha1.
    let alpha=select(1.,0.,all(rgb==vec3(0.)) && colour.a<1.);
    return vec4(rgb,alpha);
}

@group(0) @binding(2) var snapshot_sampler:sampler;
struct Out {
    @builtin(position) position:vec4<f32>,
    @location(0) @interpolate(linear) uv:vec2<f32>,
    @location(1) @interpolate(linear) colour:vec4<f32>,
}
@vertex fn filter_vertex(@location(0) position:vec4<f32>,@location(1) uv:vec2<f32>,@location(2) colour:vec4<f32>)->Out {
    return Out(position,uv,colour);
}
@fragment fn filter_fragment(input:Out)->@location(0) vec4<f32> {
    // Q=1 gives affine UV coordinates, independent of destination depth.
    let texel=textureSample(source,snapshot_sampler,input.uv)*vec4(255.,255.,255.,128.);
    let modulated=min(vec3(255.),floor(texel.rgb*input.colour.rgb/128.));
    // TCC=0 preserves vertex alpha,
    // independently of captured framebuffer alpha/TEXA expansion.
    // TEST0x5000B/0x3000B: ATE1, GREATER, AREF0. RGBAQ is a byte;
    // discard after truncation, before the GS /128 blend scale.
    let alpha_byte=min(255.,floor(input.colour.a));
    if alpha_byte<1. { discard; }
    let alpha=alpha_byte/128.;
    return vec4(modulated/255.*alpha,alpha);
}
