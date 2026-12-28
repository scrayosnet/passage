import { defineRouteMiddleware } from '@astrojs/starlight/route-data';

const SITE = 'https://passage.scrayos.net/';
const REPOSITORY = 'https://github.com/scrayosnet/passage';
const IMAGE = {
	'og:image': `${SITE}opengraph.png`,
	'og:image:width': '1200',
	'og:image:height': '630',
	'og:image:alt': 'A player walks towards a glowing portal on a floating island, next to the words: Send players to the right server',
};

/** Adds what search engines and link previews need on top of the defaults of Starlight. */
export const onRequest = defineRouteMiddleware((context) => {
	const { entry, head, siteTitle } = context.locals.starlightRoute;
	const { title, description } = entry.data;
	const landing = entry.id === '' || entry.id === 'index';
	const url = new URL(context.url.pathname, SITE).href;

	const set = (property: string, content: string) => {
		const tag = head.find(({ attrs }) => attrs?.property === property);
		if (tag) tag.attrs = { property, content };
		else head.push({ tag: 'meta', attrs: { property, content }, content: '' });
	};
	// The name of the site is shown next to the title, so it is not repeated there.
	const full = head.find(({ tag }) => tag === 'title')?.content ?? title;
	set('og:title', full.replace(` | ${siteTitle}`, ''));
	set('og:type', landing ? 'website' : 'article');
	for (const [property, content] of Object.entries(IMAGE)) set(property, content);
	// Discord colors the border of the preview with it.
	head.push({ tag: 'meta', attrs: { name: 'theme-color', content: '#ff7a3d' }, content: '' });

	const publisher = { '@type': 'Organization', name: 'ScrayosNET', url: 'https://github.com/scrayosnet' };
	const graph = landing
		? [
				{ '@type': 'WebSite', name: siteTitle, url: SITE, publisher },
				{
					'@type': 'SoftwareApplication',
					name: siteTitle,
					description,
					url: SITE,
					image: IMAGE['og:image'],
					applicationCategory: 'GameApplication',
					operatingSystem: 'Linux, macOS, Windows',
					license: `${REPOSITORY}/blob/main/LICENSE.md`,
					sameAs: REPOSITORY,
					offers: { '@type': 'Offer', price: 0, priceCurrency: 'EUR' },
					publisher,
				},
			]
		: [
				{ '@type': 'TechArticle', headline: full, description, url, image: IMAGE['og:image'], publisher },
				{
					'@type': 'BreadcrumbList',
					itemListElement: [
						{ '@type': 'ListItem', position: 1, name: siteTitle, item: SITE },
						{ '@type': 'ListItem', position: 2, name: title, item: url },
					],
				},
			];
	head.push({
		tag: 'script',
		attrs: { type: 'application/ld+json' },
		content: JSON.stringify({ '@context': 'https://schema.org', '@graph': graph }),
	});
});
