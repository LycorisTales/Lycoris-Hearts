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
    // PSMCT16 stores the framebuffer alpha MSB. TEXA TA0=TA1=128,AEM1
    // expands it into native texture bytes; a zero RGB/clear alpha texel is0.
    let alpha=select(128./255.,0.,all(rgb==vec3(0.)) && colour.a<128./255.);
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
    let texel=textureSample(source,snapshot_sampler,input.uv)*255.;
    let modulated=min(vec3(255.),floor(texel.rgb*input.colour.rgb/128.));
    // TCC=0 preserves vertex alpha,
    // independently of captured framebuffer alpha/TEXA expansion.
    // TEST0x5000B/0x3000B: ATE1, GEQUAL, AREF0, which never fails, so a
    // zero alpha still draws (and adds nothing). RGBAQ is a byte, truncated
    // before the GS /128 blend scale.
    let alpha_byte=min(255.,floor(input.colour.a));
    let alpha=alpha_byte/128.;
    // This pipeline writes RGB only, preserving As/128 as its RGB factor.
    return vec4(modulated/255.*alpha,alpha);
}

@fragment fn filter_alpha_fragment(input:Out)->@location(0) vec4<f32> {
    // The immediately following alpha-only write does not blend RGB again.
    // TCC0 means alpha comes from the interpolated native vertex byte.
    // The GEQUAL0 test passes a zero alpha, which is written.
    let alpha=min(255.,floor(input.colour.a));
    return vec4(0.,0.,0.,alpha/255.);
}
