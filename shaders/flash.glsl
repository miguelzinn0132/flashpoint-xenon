// Flash's three kinds of fill, within what xost compiles for Xenos. tools/shaders.py splits this file: each
// `//@vert name` or `//@frag name` starts an entry point, after the `//@common` part.

//@common
#version 450
layout(push_constant) uniform Push {
	vec4 linear;   // the shape's matrix, to clip space
	vec4 offsets;  // its translation, then the texture's
	vec4 texture;  // the texture's matrix
	vec4 multiply; // the colour transform, on straight alpha
	vec4 add;
	vec4 gradient; // kind (0 linear, 1 radial, 2 focal), spread (0 pad, 1 repeat, 2 reflect), focal point, atlas row
} p;

//@vert flash_vs
layout(location = 0) in vec2 position;
layout(location = 1) in vec4 color;
layout(location = 0) out vec2 out_uv;
layout(location = 1) out vec4 out_color;
void main() {
	gl_Position = vec4(p.linear.xy * position.x + p.linear.zw * position.y + p.offsets.xy, 0.0, 1.0);
	out_uv = p.texture.xy * position.x + p.texture.zw * position.y + p.offsets.zw;
	out_color = color;
}

//@frag color_fs
layout(location = 0) in vec2 uv;
layout(location = 1) in vec4 color;
layout(location = 0) out vec4 result;
void main() {
	vec4 c = clamp(color * p.multiply + p.add, 0.0, 1.0);
	result = vec4(c.rgb * c.a, c.a);
}

// Textures hold premultiplied alpha, as Ruffle's do.
//@frag bitmap_fs
layout(set = 0, binding = 0) uniform sampler2D image;
layout(location = 0) in vec2 uv;
layout(location = 1) in vec4 color;
layout(location = 0) out vec4 result;
void main() {
	vec4 t = texture(image, uv);
	vec4 c = clamp(vec4(t.rgb / max(t.a, 0.0001), t.a) * p.multiply + p.add, 0.0, 1.0);
	c.a *= step(0.0001, t.a);
	result = vec4(c.rgb * c.a, c.a);
}

// A bitmap with no colour transform, which most are.
//@frag plain_fs
layout(set = 0, binding = 0) uniform sampler2D image;
layout(location = 0) in vec2 uv;
layout(location = 1) in vec4 color;
layout(location = 0) out vec4 result;
void main() { result = texture(image, uv); }

// Gradients are rows of an atlas, 256 colours each, of straight alpha.
//@frag gradient_fs
layout(set = 0, binding = 0) uniform sampler2D image;
layout(location = 0) in vec2 uv;
layout(location = 1) in vec4 color;
layout(location = 0) out vec4 result;
void main() {
	vec2 q = uv * 2.0 - 1.0;
	// How far along from the focal point f to the circle: the t > 0 with |f + (q - f) / t| = 1. A square root and a
	// constant's division, no direction to normalise.
	float f = p.gradient.z;
	vec2 v = q - vec2(f, 0.0);
	float along = f * v.x, rest = 1.0 - f * f;
	float focal = (along + sqrt(max(along * along + rest * dot(v, v), 0.0))) / rest;
	// A radial gradient is a focal one with its focus in the middle: Xenos drew radial ones wrongly by their own sum,
	// all in their last colour.
	float t = mix(uv.x, focal, step(0.5, p.gradient.x));
	float is_repeat = step(0.5, p.gradient.y), is_reflect = step(1.5, p.gradient.y);
	float reflected = 1.0 - abs(fract(t * 0.5) * 2.0 - 1.0);
	t = mix(mix(clamp(t, 0.0, 1.0), fract(t), is_repeat), reflected, is_reflect);
	vec4 c = texture(image, vec2((t * 255.0 + 0.5) / 256.0, p.gradient.w));
	c = clamp(c * p.multiply + p.add, 0.0, 1.0);
	result = vec4(c.rgb * c.a, c.a);
}
