/**
 * A tiny build-time voxel renderer. It projects voxels onto the isometric triangle lattice, keeps the
 * front-most face per triangle, lights it and merges areas of the same color into a few flat SVG paths.
 */

type Rgb = [number, number, number];

interface Voxel {
	/** A hex color, or the prefix of custom properties like `--cloud`, which resolves to `--cloud-top` and so on. */
	color: string;
	/** Faces with the same layer end up in the same group, so they can be animated together. */
	layer: string;
	/** Emissive voxels ignore the shading. */
	emissive: boolean;
}

interface Light {
	at: [number, number, number];
	radius: number;
	color: string;
}

export interface Shape {
	fill: string;
	d: string;
	opacity?: number;
}

/** The markup for a list of shapes. A hairline stroke hides the seams between neighboring faces. */
export const paint = (shapes: Shape[]) =>
	shapes
		.map(({ fill, d, opacity }) =>
			opacity ? `<path fill="${fill}" fill-opacity="${opacity.toFixed(2)}" d="${d}"/>` : `<path fill="${fill}" stroke="${fill}" d="${d}"/>`,
		)
		.join('');

type Face = 'top' | 'left' | 'right';

/** Light comes from the left, so the right side of everything is in the shade and shadows fall to the right. */
const SUN = [-0.62, 0.34, 0.7];
const NORMALS: Record<Face, number[]> = { top: [0, 0, 1], left: [0, 1, 0], right: [1, 0, 0] };
const SHADE = '#24164f';
const SUNLIGHT = '#fff1c9';

/** The corners of each visible face, starting at the corner that all three share. */
const OUTLINES: Record<Face, string[]> = {
	top: ['c', 'nw', 'n', 'ne'],
	right: ['c', 'ne', 'se', 's'],
	left: ['c', 's', 'sw', 'nw'],
};

function corners(x: number, y: number, z: number): Record<string, number[]> {
	const cx = x - y;
	const cy = (x + y) / 2 - z;
	return {
		c: [cx, cy],
		n: [cx, cy - 1],
		ne: [cx + 1, cy - 0.5],
		se: [cx + 1, cy + 0.5],
		s: [cx, cy + 1],
		sw: [cx - 1, cy + 0.5],
		nw: [cx - 1, cy - 0.5],
	};
}

const parse = (hex: string): Rgb => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as Rgb;
const format = (rgb: Rgb) =>
	`#${rgb.map((c) => Math.round(Math.min(255, Math.max(0, c))).toString(16).padStart(2, '0')).join('')}`;

/** Blends two colors. */
function mix(from: string, to: string, amount: number): string {
	const target = parse(to);
	return format(parse(from).map((c, i) => c + (target[i] - c) * amount) as Rgb);
}

/** A stable pseudo random number in [0, 1) for a position. */
export function noise(x: number, y: number, z = 0): number {
	const n = Math.sin(x * 127.1 + y * 311.7 + z * 74.7) * 43758.5453;
	return n - Math.floor(n);
}

/** Like `noise`, but with gradual transitions between whole positions. */
export function smoothNoise(x: number, y: number): number {
	const [x0, y0] = [Math.floor(x), Math.floor(y)];
	const [u, v] = [x - x0, y - y0].map((t) => t * t * (3 - 2 * t));
	const mix = (a: number, b: number, t: number) => a + (b - a) * t;
	return mix(mix(noise(x0, y0), noise(x0 + 1, y0), u), mix(noise(x0, y0 + 1), noise(x0 + 1, y0 + 1), u), v);
}

export class Voxels {
	private readonly voxels = new Map<string, Voxel>();

	set(x: number, y: number, z: number, color: string, layer = 'base', emissive = false): this {
		this.voxels.set(`${x},${y},${z}`, { color, layer, emissive });
		return this;
	}

	has(x: number, y: number, z: number): boolean {
		return this.voxels.has(`${x},${y},${z}`);
	}

	/** Fills a cuboid, all bounds are inclusive. */
	box([x0, y0, z0]: number[], [x1, y1, z1]: number[], color: string, layer = 'base', emissive = false): this {
		for (let x = x0; x <= x1; x++)
			for (let y = y0; y <= y1; y++)
				for (let z = z0; z <= z1; z++) this.set(x, y, z, color, layer, emissive);
		return this;
	}

	/** Copies all voxels of another model into this one. */
	add(other: Voxels, [dx, dy, dz]: number[]): this {
		for (const [key, voxel] of other.voxels) {
			const [x, y, z] = key.split(',').map(Number);
			this.voxels.set(`${x + dx},${y + dy},${z + dz}`, voxel);
		}
		return this;
	}

	render(unit: number, light?: Light): { layers: Record<string, Shape[]>; glow: Shape[] } {
		const layers = new Map<string, Map<string, Triangle[]>>();
		const glow = new Map<number, Triangle[]>();
		for (const { at, face, voxel, triangle } of this.visible()) {
			const fills = layers.get(voxel.layer) ?? new Map<string, Triangle[]>();
			layers.set(voxel.layer, fills);
			push(fills, voxel.emissive ? voxel.color : this.shade(voxel.color, face, at), triangle);

			if (light && !voxel.emissive) {
				const distance = Math.hypot(...at.map((v, axis) => v - light.at[axis]));
				const facing = face === 'right' ? 0.35 : 1;
				const level = Math.round(Math.max(0, 1 - distance / light.radius) ** 1.5 * facing * 8);
				if (level > 0) push(glow, level, triangle);
			}
		}

		return {
			layers: Object.fromEntries(
				[...layers].map(([name, fills]) => [name, [...fills].map(([fill, triangles]) => ({ fill, d: outline(triangles, unit) }))]),
			),
			glow: [...glow].map(([level, triangles]) => ({ fill: light?.color ?? '', d: outline(triangles, unit), opacity: level * 0.09 })),
		};
	}

	/** The shadow that another model casts onto this one. */
	shadowOf(caster: Voxels, unit: number): Shape[] {
		const triangles = this.visible()
			.filter(({ at, face }) => face !== 'right' && !this.shaded(face, at) && caster.shaded(face, at))
			.map(({ triangle }) => triangle);
		return [{ fill: SHADE, d: outline(triangles, unit), opacity: 0.42 }];
	}

	/** The front-most face for every triangle of the lattice. */
	private visible() {
		const front = new Map<string, { depth: number; at: number[]; face: Face; voxel: Voxel; triangle: Triangle }>();
		for (const [key, voxel] of this.voxels) {
			const at = key.split(',').map(Number);
			const [x, y, z] = at;
			const corner = corners(x, y, z);
			const depth = x + y + z;
			for (const [face, [center, a, b, c]] of Object.entries(OUTLINES) as [Face, string[]][]) {
				const [nx, ny, nz] = NORMALS[face];
				if (this.has(x + nx, y + ny, z + nz)) continue;
				for (const names of [[center, a, b], [center, b, c]]) {
					const triangle = names.map((name) => corner[name]);
					const id = [0, 1].map((axis) => triangle.reduce((sum, point) => sum + point[axis], 0)).join();
					if ((front.get(id)?.depth ?? -Infinity) < depth) front.set(id, { depth, at, face, voxel, triangle });
				}
			}
		}
		return [...front.values()];
	}

	/** Whether something stands between a face and the sun. */
	private shaded(face: Face, at: number[]): boolean {
		const start = at.map((v, axis) => v + NORMALS[face][axis] * 0.55);
		for (let step = 1; step < 90; step++) {
			const [x, y, z] = start.map((v, axis) => Math.round(v + SUN[axis] * step * 0.5));
			if ((x !== at[0] || y !== at[1] || z !== at[2]) && this.has(x, y, z)) return true;
		}
		return false;
	}

	private shade(color: string, face: Face, at: number[]): string {
		if (color.startsWith('--')) return `var(${color}-${face})`;
		// Corners between two surfaces get less light.
		const [nx, ny, nz] = NORMALS[face];
		const [x, y, z] = [at[0] + nx, at[1] + ny, at[2] + nz];
		const around = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];
		const walls = around.filter(([dx, dy, dz]) => dx * nx + dy * ny + dz * nz === 0 && this.has(x + dx, y + dy, z + dz)).length;

		const dark = { top: 0, left: 0.14, right: 0.46 }[face] + Math.min(walls, 2) * 0.07;
		const lit = face !== 'right' && !this.shaded(face, at);
		const base = lit ? mix(color, SUNLIGHT, face === 'top' ? 0.1 : 0) : color;
		return mix(base, SHADE, dark + (lit || face === 'right' ? 0 : 0.3));
	}
}

type Triangle = number[][];

function push<K>(groups: Map<K, Triangle[]>, key: K, triangle: Triangle) {
	const group = groups.get(key);
	if (group) group.push(triangle);
	else groups.set(key, [triangle]);
}

/** Merges triangles into the outlines of the areas they cover. */
function outline(triangles: Triangle[], unit: number): string {
	// An edge that two triangles share runs in both directions and cancels out.
	const edges = new Map<string, number[][]>();
	for (const triangle of triangles) {
		triangle.forEach((from, i) => {
			const to = triangle[(i + 1) % 3];
			const back = edges.get(to.join());
			const shared = back?.findIndex((point) => point.join() === from.join()) ?? -1;
			if (back && shared >= 0) back.splice(shared, 1);
			else edges.set(from.join(), [...(edges.get(from.join()) ?? []), to]);
		});
	}

	let d = '';
	for (const [key, ends] of edges) {
		while (ends.length > 0) {
			const start = key.split(',').map(Number);
			const points = [start];
			for (let next = ends.pop(); next && next.join() !== key; next = edges.get(next.join())?.pop()) points.push(next);

			const bends = points.filter(([x, y], i) => {
				const [ax, ay] = points[(i + points.length - 1) % points.length];
				const [bx, by] = points[(i + 1) % points.length];
				return (x - ax) * (by - y) !== (y - ay) * (bx - x);
			});
			const [first, ...rest] = bends.map((point) => point.map((v) => Math.round(v * unit * 10) / 10));
			const offsets = rest.map((point, i) => point.map((v, axis) => +(v - (rest[i - 1] ?? first)[axis]).toFixed(1)).join(' '));
			d += `M${first.join(' ')}l${offsets.join(' ')}z`;
		}
	}
	return d.replaceAll(' -', '-');
}
