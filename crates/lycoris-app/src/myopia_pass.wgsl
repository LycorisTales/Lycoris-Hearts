@group(0) @binding(0) var filter_texture:texture_2d<f32>;
@group(1) @binding(0) var destination:GS_DESTINATION_TEXTURE;
struct Vertex {
    @builtin(position) position:vec4<f32>,
    @location(0) @interpolate(linear) uv:vec2<f32>,
    @location(1) @interpolate(flat) alpha:f32,
    @location(2) @interpolate(flat) flags:u32,
}
@vertex fn vertex(@location(0) position:vec4<f32>,@location(1) uv:vec2<f32>,
    @location(2) alpha:f32,@location(3) flags:u32)->Vertex {
    return Vertex(position,uv,alpha,flags);
}
fn mosaic_texel(point:vec2<i32>,mask:i32)->vec3<i32> {
    // SetMosaicLevel: WMS/WMT=REGION_REPEAT, MINU=MINV=mask (Myopia 1F8;
    // character levels 1FD/1F8/3F0), MAXU=MAXV=0. Apply to each bilinear
    // contributor before lookup.
    let coordinate=point&vec2<i32>(mask);
    return vec3<i32>(round(textureLoad(filter_texture,coordinate,0).rgb*255.0));
}
fn mosaic(uv:vec2<f32>,mode:u32,mask:i32)->vec3<i32> {
    let point=uv*vec2<f32>(textureDimensions(filter_texture));
    if mode==0u {return mosaic_texel(vec2<i32>(floor(point)),mask);}
    let linear=point-vec2(0.5);
    let lower=vec2<i32>(floor(linear));
    let weight=vec2<i32>(floor(fract(linear)*16.0));
    let inverse=vec2(16)-weight;
    let a=mosaic_texel(lower,mask);let b=mosaic_texel(lower+vec2(1,0),mask);
    let c=mosaic_texel(lower+vec2(0,1),mask);let d=mosaic_texel(lower+vec2(1,1),mask);
    return (a*inverse.x*inverse.y+b*weight.x*inverse.y+c*inverse.x*weight.y+d*weight.x*weight.y)>>vec3<u32>(8u);
}
@fragment fn fragment(input:Vertex GS_SAMPLE_PARAM)->@location(0) vec4<f32> {
    let alpha=i32(input.alpha);
    // Prepare TEST3000B: alpha GREATER0, depth ALWAYS, ZMSK1.
    if alpha==0 {discard;}
    let source=mosaic(input.uv,(input.flags>>8u)&0xffu,i32(input.flags>>16u));
    var colour=source;
    if (input.flags&1u)!=0u {
        let previous=textureLoad(destination,vec2<i32>(input.position.xy),GS_SAMPLE_INDEX);
        let cd=vec3<i32>(round(previous.rgb*255.0));
        colour=clamp(((source-cd)*alpha>>vec3<u32>(7u))+cd,vec3(0),vec3(255));
    }
    // Preserve the native framebuffer byte independently of the RGB factor.
    return vec4(vec3<f32>(colour)/255.0,input.alpha/255.0);
}
