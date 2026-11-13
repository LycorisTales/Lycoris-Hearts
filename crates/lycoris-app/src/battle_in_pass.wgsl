// Battle-entry cross-fade; all colour words below remain in GS byte space.
struct Uniforms {
    display_center: vec4<f32>,
    blit_clut: vec4<f32>,
    previous: vec4<f32>,
    plane: vec4<f32>,
    strip: vec4<f32>,
}
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;
@group(0) @binding(2) var<uniform> state: Uniforms;
@group(0) @binding(3) var original_mask_alpha: texture_2d<u32>;
@group(0) @binding(4) var scene: texture_2d<f32>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
}
@vertex fn fullscreen(@builtin(vertex_index) index: u32) -> VertexOut {
    let p=array<vec2<f32>,3>(vec2(-1.0,-1.0),vec2(3.0,-1.0),vec2(-1.0,3.0));
    var output: VertexOut;output.position=vec4(p[index],0.0,1.0);output.uv=vec2(p[index].x*0.5+0.5,0.5-p[index].y*0.5);output.alpha=128.0;return output;
}
@vertex fn fan_vertex(@location(0) position: vec2<f32>,@location(1) uv: vec2<f32>,@location(2) alpha: f32) -> VertexOut {
    var output: VertexOut;output.position=vec4(position,0.0,1.0);output.uv=uv;output.alpha=alpha;return output;
}
fn gs_byte(colour:vec4<f32>)->vec4<f32>{return floor(colour*255.0+vec4(0.5));}
fn gs_blend(source:vec3<f32>,destination:vec3<f32>,alpha:f32)->vec3<f32>{return clamp(floor((source-destination)*alpha/128.0)+destination,vec3(0.0),vec3(255.0));}
// GS linear filtering uses four fractional coordinate bits, and the CLUT
// lookup occurs at each contributing texel before filtering its alpha.
fn sample_gs(coordinate:vec2<f32>,limit:vec2<i32>)->vec4<f32>{
    let c=coordinate-vec2(0.5);let p=vec2<i32>(floor(c));let f=floor(fract(c)*16.0)/16.0;
    let a=gs_byte(textureLoad(image,clamp(p,vec2(0),limit),0));let b=gs_byte(textureLoad(image,clamp(p+vec2(1,0),vec2(0),limit),0));
    let c0=gs_byte(textureLoad(image,clamp(p+vec2(0,1),vec2(0),limit),0));let d=gs_byte(textureLoad(image,clamp(p+vec2(1),vec2(0),limit),0));return floor(mix(mix(a,b,f.x),mix(c0,d,f.x),f.y));
}
@fragment fn copy_image(vertex:VertexOut)->@location(0) vec4<f32>{return textureSampleLevel(image,image_sampler,vertex.uv,0.0);}
// Scene attachments and retained blur images both keep GS bytes/255,
// including alpha's low seven bits when FBA sets its most significant bit.
@fragment fn capture_scene(vertex:VertexOut)->@location(0) vec4<f32>{
    let colour=textureSampleLevel(image,image_sampler,vertex.uv,0.0);
    return colour;
}
@fragment fn present_image(vertex:VertexOut)->@location(0) vec4<f32>{
    let colour=textureSampleLevel(image,image_sampler,vertex.uv,0.0);
    return colour;
}
@fragment fn previous_frame(vertex:VertexOut)->@location(0) vec4<f32>{
    let dimensions=vec2<f32>(textureDimensions(image));let pixel=vertex.uv*state.display_center.xy;
    // The previous-frame blit's XYZ words subtract 16/16 from X and 11/16 from Y.
    let coordinate=(pixel+vec2(1.0,0.6875))*dimensions/state.display_center.xy;
    let texel=sample_gs(coordinate,vec2<i32>(textureDimensions(image))-vec2(1));
    return vec4(min(vec3(255.0),floor(texel.rgb*state.previous.rgb/128.0)),state.previous.a)/255.0;
}
@fragment fn current_frame(vertex:VertexOut)->@location(0) vec4<f32>{
    let pixel=vertex.uv*state.display_center.xy;
    if pixel.x<state.strip.x||pixel.x>=state.strip.y||pixel.y<state.strip.z||pixel.y>=state.strip.w {discard;}
    let dimensions=vec2<f32>(textureDimensions(image));let destination=sample_gs(vertex.uv*dimensions,vec2<i32>(textureDimensions(image))-vec2(1));
    let source=(pixel-state.display_center.zw)/state.blit_clut.x+state.display_center.zw;
    // The current-frame blit uses REGION_CLAMP W-5,H-7, colour 0x40828282,
    // ALPHA=0x44, and ten independent 64-pixel texture strips.
    let limit=vec2<i32>(textureDimensions(image))-vec2(5,7);let texel=sample_gs(source*dimensions/state.display_center.xy,limit);
    let modulated=min(vec3(255.0),floor(texel.rgb*130.0/128.0));return vec4(gs_blend(modulated,destination.rgb,64.0),64.0)/255.0;
}
fn calc_clut(alpha:u32)->f32 {
    let low=u32(state.blit_clut.z);let high=u32(state.blit_clut.w);
    if alpha<low {return 0.0;}if alpha<high {return f32(min(128u,low+((alpha-low)<<7u)/(high-low)));}return 128.0;
}
fn mask_texel(point:vec2<i32>)->f32{
    let dimensions=vec2<i32>(textureDimensions(original_mask_alpha));let wrapped=((point%dimensions)+dimensions)%dimensions;
    return calc_clut(textureLoad(original_mask_alpha,wrapped,0).r);
}
@fragment fn fan_mask(vertex:VertexOut)->@location(0) vec4<f32>{
    let coordinate=vertex.uv*vec2<f32>(textureDimensions(original_mask_alpha))-vec2(0.5);let point=vec2<i32>(floor(coordinate));let f=floor(fract(coordinate)*16.0)/16.0;
    let alpha=floor(mix(mix(mask_texel(point),mask_texel(point+vec2(1,0)),f.x),mix(mask_texel(point+vec2(0,1)),mask_texel(point+vec2(1)),f.x),f.y));
    return vec4(0.0,0.0,0.0,min(255.0,floor(alpha*floor(vertex.alpha)/128.0))/255.0);
}
@fragment fn composite_scene(vertex:VertexOut)->@location(0) vec4<f32>{
    let dimensions=vec2<f32>(textureDimensions(image));let destination=sample_gs(vertex.uv*dimensions,vec2<i32>(textureDimensions(image))-vec2(1));
    let pixel=vertex.uv*state.display_center.xy;let source=(pixel-state.display_center.zw)/state.blit_clut.y+state.display_center.zw;let uv=source/state.display_center.xy;
    var colour=destination.rgb;
    if all(uv>=vec2(0.0))&&all(uv<vec2(1.0)) {let captured=gs_byte(textureSampleLevel(scene,image_sampler,uv,0.0));colour=gs_blend(captured.rgb,destination.rgb,destination.a);}
    // The capture blit blends with ALPHA=0x54, then the final coloured plane
    // with ALPHA=0x44. Alpha keeps the plane's own byte.
    return vec4(gs_blend(state.plane.rgb,colour,state.plane.a),state.plane.a)/255.0;
}
