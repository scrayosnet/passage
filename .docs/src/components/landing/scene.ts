import { noise, smoothNoise, Voxels } from './voxel';

/** Everything is built from blocks like in the game, each of them four voxels wide. */
const BLOCK = 4;
const UNIT = 5;

/** The color of a voxel, depending on its position. */
type Material = (x: number, y: number, z: number) => string;

const speckled = (color: string, speck: string, share: number): Material => (x, y, z) => (noise(x, y, z) < share ? speck : color);
/** Slabs with a joint along every block. */
const tiled = (color: string, joint: string): Material => (x, y) => ((x & 3) === 0 || (y & 3) === 0 ? joint : color);
const striped = (color: string, stripe: string): Material => (_x, _y, z) => (z & 2 ? color : stripe);

const dirt = speckled('#93603f', '#7d4f35', 0.1);
const stone = speckled('#7d7796', '#6a6484', 0.1);
const slate = speckled('#6f6889', '#7d7796', 0.08);
const paving = tiled('#a9a3bb', '#8f89a4');
const planks = striped('#c08a55', '#b07b49');

const GROUND: Record<string, Material> = {
	g: speckled('#74b657', '#86c565', 0.07),
	p: paving,
	s: speckled('#ecd096', '#dfc083', 0.06),
	w: speckled('#4aa3e8', '#7cc3f5', 0.08),
	f: (_x, y) => (y & 1 ? '#6d4630' : '#825439'),
};

/** A floating island from a floor plan with one letter per block. The first row and column are the farthest. */
class Island extends Voxels {
	private readonly plan: string[];
	private readonly offset: number[];

	constructor(plan: string[]) {
		super();
		this.plan = plan;
		this.offset = [plan[0].length * 2, plan.length * 2];
		plan.forEach((row, by) => [...row].forEach((letter, bx) => {
			if (letter !== '.') this.ground(bx, by, letter);
		}));
	}

	/** The position of the first voxel of a block, one above the ground. */
	at(bx: number, by: number, z = 1): number[] {
		return [bx * BLOCK - this.offset[0], by * BLOCK - this.offset[1], z];
	}

	/** Fills a cuboid of voxels with a material. */
	fill([x0, y0, z0]: number[], [width, length, height]: number[], material: Material): this {
		for (let x = x0; x < x0 + width; x++)
			for (let y = y0; y < y0 + length; y++)
				for (let z = z0; z < z0 + height; z++) this.set(x, y, z, material(x, y, z));
		return this;
	}

	/** A trunk with a stepped crown on top. */
	tree(bx: number, by: number, height: number, [light, medium, dark]: string[]): this {
		const [x, y] = this.at(bx, by).map((v) => v + 1);
		this.fill([x, y, 1], [2, 2, height], (_x, _y, z) => (z % 3 ? '#6f4a35' : '#5f3e2d'));
		const crown = [6, 6, 6, 6, 6, 4, 4, 4];
		crown.forEach((half, layer) => {
			for (let dx = 1 - half; dx <= half; dx++)
				for (let dy = 1 - half; dy <= half; dy++) {
					// Notched edges soften the crown without fraying it.
					if (Math.abs(dx - 0.5) + Math.abs(dy - 0.5) > half * 2 - 1.5) continue;
					const leaf = noise(x + dx, y + dy, layer);
					this.set(x + dx, y + dy, height + layer - 1, leaf < 0.1 ? dark : leaf > 0.9 || layer > 6 ? light : medium);
				}
		});
		return this;
	}

	lantern(bx: number, by: number): this {
		const [x, y] = this.at(bx, by).map((v) => v + 1);
		this.fill([x, y, 1], [1, 1, 6], () => '#5a4a63').fill([x, y, 8], [2, 2, 1], () => '#5a4a63');
		return this.box([x, y, 6], [x + 1, y + 1, 7], '#ffc46b', 'base', true);
	}

	private ground(bx: number, by: number, letter: string) {
		const [x, y] = this.at(bx, by);
		// The farther from the edge, the deeper the rock below.
		const missing = (dx: number, dy: number) => (this.plan[by + dy]?.[bx + dx] ?? '.') === '.';
		let edge = 1;
		while (edge < 4 && ![[edge, 0], [-edge, 0], [0, edge], [0, -edge], [edge - 1, edge - 1], [1 - edge, edge - 1], [edge - 1, 1 - edge], [1 - edge, 1 - edge]].some(([dx, dy]) => missing(dx, dy))) edge++;
		const depth = edge + (edge > 1 && noise(bx, by) < 0.35 ? 1 : 0);

		this.fill([x, y, 1 - BLOCK * depth], [BLOCK, BLOCK, BLOCK * depth], (vx, vy, vz) => (vz > -6 + (noise(bx, by, 1) < 0.5 ? 2 : 0) ? dirt(vx, vy, vz) : (noise(bx, by, vz >> 2) < 0.4 ? slate : stone)(vx, vy, vz)));
		this.fill([x, y, 0], [BLOCK, BLOCK, 1], GROUND[letter]);
		if (letter === 'p') this.fill([x, y, -3], [BLOCK, BLOCK, 3], () => '#8f89a4');
		// Grass hangs over the edge.
		if (letter === 'g') this.fill([x, y, -1], [BLOCK, BLOCK, 1], (vx, vy) => ((vx * 3 + vy * 5) % 4 === 0 ? '#93603f' : '#65a54b'));
	}
}

const OAK = ['#6fb35c', '#559a55', '#43824f'];
const CHERRY = ['#ffc6dc', '#f7a3c5', '#e284b0'];

function hubPlan() {
	const island = new Island([
		'...gggg...',
		'.gggggggg.',
		'gggggggggg',
		'gggggggggg',
		'gppppppppg',
		'gppppppppg',
		'gggppppggg',
		'gggppppggg',
		'.ggppppgg.',
		'...pppp...',
	]);
	// Two steps lead up to the portal.
	island.fill([-15, -5, 1], [30, 8, 1], tiled('#8d86a3', '#79728f')).fill([-13, -4, 2], [26, 6, 1], tiled('#a9a3bb', '#8f89a4'));
	return island.tree(1, 1, 7, OAK).lantern(2, 7).lantern(7, 7);
}

export function hubIsland() {
	const island = hubPlan();
	return {
		...island.render(UNIT, { at: [0, 5, 10], radius: 22, color: '#ff5a1f' }),
		portalShadow: island.shadowOf(portalModel(), UNIT),
		proxyShadow: island.shadowOf(proxyModel(), UNIT),
	};
}

/** The Passage logo as a portal: four blades around a glowing surface. */
function portalModel() {
	const voxels = new Voxels();
	const center = 20;
	for (let x = -18; x <= 18; x++) {
		for (let dz = -18; dz <= 18; dz++) {
			const distance = Math.hypot(x, dz);
			const angle = Math.atan2(dz, x);
			// Each blade grows over a quarter turn and then falls back to the ring.
			const blade = (((angle / (Math.PI / 2) + 0.35) % 1) + 1) % 1;
			const rim = 13.2 + blade * 4.6;
			if (distance <= 11.4) {
				const depth = distance + Math.sin(angle * 4 + distance * 0.4) * 1.25;
				const color = ['#fff0dc', '#ffc9b8', '#ff8f9c', '#f2559a', '#c42fa0', '#8d229c', '#5f1d8c'][Math.max(0, Math.min(6, Math.floor(depth / 1.75)))];
				voxels.set(x, -1, center + dz, color, `surface${Math.min(3, Math.floor(distance / 3))}`, true);
			} else if (distance <= rim) {
				// The blades overlap like those of a turbine: the thick end lies in front of the next thin one.
				const front = blade > 0.5 ? 1 : 0;
				const color = distance < 12.6 ? '#ffb27a' : distance > rim - 1.3 ? '#d9481c' : '#f56a30';
				voxels.box([x, -3, center + dz], [x, front, center + dz], color, 'ring');
			}
		}
	}
	return voxels;
}

export const portal = () => portalModel().render(UNIT).layers;

/** The counterpart to the portal: a plain rack that all traffic has to squeeze through. */
function proxyModel() {
	const voxels = new Voxels();
	voxels.box([-8, -6, 3], [7, 3, 26], '#6a6380');
	for (let z = 5; z < 25; z += 5) {
		voxels.box([-7, 3, z], [6, 3, z + 3], '#2f2942').box([7, -5, z], [7, 2, z + 3], '#3d3654');
		voxels.box([0, 3, z + 1], [5, 3, z + 2], '#443c5c');
		for (const x of [-6, -4, -2]) voxels.set(x, 3, z + 2, x === -2 && z % 2 ? '#ffd27a' : '#8fe39a', 'leds', true);
	}
	return voxels;
}

export const proxy = () => proxyModel().render(UNIT).layers;

export function lobby() {
	const island = new Island([
		'..gggg..',
		'.gggggg.',
		'gggggggg',
		'ggppppgg',
		'ggppppgg',
		'gggppggg',
		'.ggppgg.',
		'...pp...',
	]);
	// The fountain
	const [x, y] = island.at(3, 3);
	island.fill([x - 1, y - 1, 1], [10, 10, 2], tiled('#c9c3d8', '#aaa3bd')).fill([x, y, 2], [8, 8, 1], GROUND.w);
	island.fill([x + 3, y + 3, 2], [2, 2, 6], () => '#c9c3d8').fill([x + 2, y + 2, 7], [4, 4, 1], () => '#7cc3f5');
	island.tree(1, 1, 8, CHERRY).tree(6, 1, 5, CHERRY).lantern(1, 5).lantern(6, 5);
	// Petals on the ground
	for (const [px, py] of [[-9, -3], [-12, 0], [-6, -6], [11, -3], [8, -1], [-13, 5], [12, 4]]) island.set(px, py, 0, '#f7a3c5');
	return island.render(UNIT).layers.base;
}

export function survival() {
	const island = new Island([
		'..ggggg.',
		'.ggggggg',
		'gggggggg',
		'gggggggg',
		'ggggggww',
		'gfffgwww',
		'gfffgww.',
		'.gg..w..',
	]);
	// The hut: log corners, plank walls and a gable roof with an overhang
	const [x, y] = island.at(1, 1);
	const [width, length] = [16, 11];
	island.fill([x, y, 1], [width, length, 9], planks).fill([x, y, 1], [width, length, 1], () => '#8f89a4');
	for (const [cx, cy] of [[0, 0], [width - 1, 0], [0, length - 1], [width - 1, length - 1]]) island.fill([x + cx, y + cy, 1], [1, 1, 9], () => '#6f4a35');
	for (let step = 0; step <= 6; step++) {
		island.fill([x + 1, y + step, 10 + step], [width - 2, length - step * 2, 1], planks);
		for (const row of [y - 1 + step, y + length - step]) island.fill([x - 1, row, 9 + step], [width + 2, 1, 2], (_x, _y, z) => (z & 1 ? '#a8483c' : '#bd5a47'));
	}
	const front = y + length - 1;
	island.fill([x + 3, front, 1], [4, 1, 7], () => '#6f4a35').fill([x + 4, front, 2], [2, 1, 5], () => '#8a5a3a');
	island.box([x + 10, front, 4], [x + 12, front, 6], '#ffd98a', 'base', true);
	island.box([x + width - 1, y + 4, 4], [x + width - 1, y + 6, 6], '#ffd98a', 'base', true);
	// Wheat on the field
	const [fx, fy] = island.at(1, 5);
	for (let cx = 0; cx < 12; cx += 2) for (let cy = 0; cy < 8; cy += 2) island.fill([fx + cx, fy + cy, 1], [1, 1, 2 + ((cx + cy) & 2) / 2], (_x, _y, z) => (z > 1 ? '#f2cf5b' : '#8fbf4d'));
	// The pond runs over the edge.
	const [wx, wy] = island.at(5, 7);
	island.fill([wx, wy + BLOCK, -15], [BLOCK, 1, 16], (vx, _y, z) => ((z + vx * 3) % 5 === 0 ? '#a5d8fb' : '#5fb0ee'));
	return island.tree(6, 1, 6, OAK).render(UNIT).layers.base;
}

export function arena() {
	const island = new Island([
		'..pppp..',
		'.pppppp.',
		'ppsssspp',
		'ppsssspp',
		'ppsssspp',
		'ppsssspp',
		'.pppppp.',
		'..pppp..',
	]);
	const pillar = (bx: number, by: number, height: number) => {
		const [x, y] = island.at(bx, by);
		island.fill([x, y, 1], [4, 4, 1], () => '#a59eb8').fill([x + 1, y + 1, 2], [2, 2, height], () => '#cdc7db').fill([x, y, height + 2], [4, 4, 1], () => '#e2ddec');
	};
	// A gate with a banner at the back, broken pillars in front
	pillar(2, 0, 13);
	pillar(5, 0, 13);
	const [x, y] = island.at(2, 0);
	island.fill([x - 1, y, 16], [18, 4, 2], tiled('#cdc7db', '#b3acc6')).fill([x + 6, y + 2, 8], [4, 1, 8], (_x, _y, z) => (z === 9 ? '#d9b3ff' : '#8b4fd0'));
	pillar(0, 2, 9);
	pillar(0, 5, 4);
	pillar(7, 2, 9);
	pillar(7, 5, 3);
	return island.render(UNIT).layers.base;
}

/** A small rock without a server on it. */
export function rock() {
	return new Island(['.gg.', 'gggg', 'gggg', '.gg.']).tree(1, 1, 8, OAK).render(UNIT).layers.base;
}

/** A sea of clouds, by default wide enough to fill ultrawide screens below the islands. */
export function cloudSea(columns = 62, rows = 13, unit = 26) {
	const voxels = new Voxels();
	for (let column = -columns; column <= columns; column++) {
		for (let row = 0; row <= rows; row++) {
			if ((column + row) % 2 !== 0) continue;
			const [x, y] = [(row + column) / 2, (row - column) / 2];
			// Wide terraces instead of single peaks, like the clouds above
			const height = Math.floor(smoothNoise(Math.floor(x / 2) / 2.5 + 40, Math.floor(y / 2) / 2.5 + 40) * 2.9);
			voxels.box([x, y, height - 4], [x, y, height], '--cloud');
		}
	}
	return voxels.render(unit).layers.base;
}

const CLOUDS = [
	['...##....', '.#######.', '#########', '.#####...'],
	['..####...', '#######..', '.########', '....###..'],
];

/** A flat, blocky cloud. */
export function cloud(variant: number) {
	const voxels = new Voxels();
	CLOUDS[variant].forEach((row, y) =>
		[...row].forEach((cell, x) => {
			if (cell === '#') voxels.box([x * 2 - 9, y * 2 - 4, 0], [x * 2 - 8, y * 2 - 3, 1], '--cloud');
		}),
	);
	return voxels.render(9).layers.base;
}

/** A cookie with a bite taken out of it and the crumbs next to it. */
export function cookie() {
	const voxels = new Voxels();
	const bitten = (x: number, y: number) => [[10, -5, 4.7], [5, -10, 3.9], [11, 0, 2.6]].some(([bx, by, size]) => Math.hypot(x - bx, y - by) < size);
	for (let x = -12; x <= 12; x++) {
		for (let y = -12; y <= 12; y++) {
			const distance = Math.hypot(x, y);
			if (distance > 11.6 || bitten(x, y)) continue;
			// Baked darker towards the rim, with a slightly raised middle
			const top = distance < 8.6 ? 3 : distance < 10.6 ? 2 : 1;
			voxels.box([x, y, -1], [x, y, top], '#b8733a').set(x, y, top, ['#cf8b48', '#dc9d56', '#e8b06a'][top - 1]);
		}
	}
	for (const [x, y, size] of [[-6, -5, 2], [-1, 0, 3], [4, 5, 2], [-6, 4, 3], [-1, -7, 2], [6, 1, 2], [0, 7, 2], [-9, -1, 1]])
		voxels.box([x, y, 3], [x + size - 1, y + 1, 4], '#5b3326').set(x, y, 4, '#7a4a38');
	voxels.box([10, -5, -1], [11, -4, 0], '#dc9d56').set(13, -4, -1, '#cf8b48').set(9, -8, -1, '#5b3326');
	return voxels.render(6).layers.base;
}

/** A chat message with a sender, two lines of text and a seal that proves its origin. */
export function message() {
	const voxels = new Voxels();
	for (let x = -14; x <= 14; x++)
		for (let z = 0; z <= 14; z++)
			if (Math.max(Math.abs(x) - 12, 0) + Math.max(Math.abs(z - 7) - 5, 0) < 3) voxels.box([x, -1, z], [x, 0, z], '--paper');
	for (let step = 0; step < 4; step++) voxels.box([-10, -1, -1 - step], [-7 - step, 0, -1 - step], '--paper');
	// The sender in the usual eight by eight pixels, simplified to five by five
	voxels.box([-11, 0, 5], [-7, 1, 9], '#e9b48c').box([-11, 0, 8], [-7, 1, 9], '#5b2c83').set(-10, 1, 7, '#3b2a55').set(-8, 1, 7, '#3b2a55');
	voxels.box([-4, 0, 9], [8, 0, 9], '#a99cc4').box([-4, 0, 6], [4, 0, 6], '#c9bfdd');
	for (let x = -5; x <= 5; x++)
		for (let z = -5; z <= 5; z++) if (Math.hypot(x, z) < 5.4) voxels.box([x + 11, 1, z + 2], [x + 11, 2, z + 2], Math.hypot(x, z) > 4.3 ? '#1f8a5b' : '#2fae74');
	for (const [x, z] of [[-3, 0], [-2, -1], [-1, -2], [0, -1], [1, 0], [2, 1], [3, 2]]) voxels.box([x + 11, 2, z + 2], [x + 11, 2, z + 3], '#f3fff8');
	return voxels.render(5.4).layers.base;
}

export interface Outfit {
	hair: string;
	skin: string;
	shirt: string;
	legs: string;
}

/** A player in the usual proportions, looking towards the bottom left. */
export function player({ hair, skin, shirt, legs }: Outfit) {
	const voxels = new Voxels();
	voxels.box([-4, 0, 0], [-1, 3, 11], legs).box([0, 0, 0], [3, 3, 11], legs);
	voxels.box([-4, 0, 0], [3, 3, 1], '#3b3347');
	voxels.box([-4, 0, 12], [3, 3, 23], shirt);
	voxels.box([-8, 0, 12], [-5, 3, 23], shirt).box([4, 0, 12], [7, 3, 23], shirt);
	voxels.box([-8, 0, 12], [-5, 3, 17], skin).box([4, 0, 12], [7, 3, 17], skin);
	voxels.box([-4, -2, 24], [3, 5, 31], skin);
	voxels.box([-4, -2, 30], [3, 5, 31], hair).box([-4, -2, 26], [3, 1, 31], hair);
	voxels.set(-3, 5, 27, '#ffffff').set(-2, 5, 27, '#3b2a55').set(1, 5, 27, '#3b2a55').set(2, 5, 27, '#ffffff');
	return voxels.render(1.15).layers.base;
}
