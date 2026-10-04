@group(0) @binding(0) var source:texture_2d<f32>;
@group(0) @binding(1) var image_sampler:sampler;
@group(0) @binding(2) var<uniform> rgba:vec4<f32>;
struct Vertex { @builtin(position) position:vec4<f32>, @location(0) uv:vec2<f32> }
@vertex fn vs(@builtin(vertex_index) i:u32)->Vertex {
 let p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));
 return Vertex(vec4(p[i],0.,1.),p[i]*vec2(.5,-.5)+vec2(.5));
}
@fragment fn capture(v:Vertex)->@location(0) vec4<f32> {
 return textureSampleLevel(source,image_sampler,v.uv,0.);
}
@fragment fn draw(v:Vertex)->@location(0) vec4<f32> {
 let texel=textureSample(source,image_sampler,v.uv);
 let rgb=min(vec3(255.),floor(texel.rgb*255.*rgba.rgb/128.))/255.;
 let alpha=rgba.a/128.;
 return vec4(rgb*alpha,alpha);
}
@fragment fn draw_alpha(v:Vertex)->@location(0) vec4<f32> {
 return vec4(0.,0.,0.,rgba.a/255.);
}
