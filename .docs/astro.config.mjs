// @ts-check
import {defineConfig, fontProviders} from 'astro/config';
import starlight from '@astrojs/starlight';
import mermaid from "astro-mermaid";
import sitemap from '@astrojs/sitemap';
import starlightLlmsTxt from "starlight-llms-txt";

import tailwindcss from '@tailwindcss/vite';

// https://astro.build/config
export default defineConfig({
    site: 'https://passage.scrayos.net/',
    // Downloaded at build time and served from our own origin.
    fonts: [
        {
            provider: fontProviders.fontsource(),
            name: 'Gabarito',
            cssVariable: '--font-display',
            weights: ['500 800'],
            styles: ['normal'],
            subsets: ['latin'],
        },
        {
            provider: fontProviders.fontsource(),
            name: 'Onest',
            cssVariable: '--font-body',
            weights: ['400 700'],
            styles: ['normal'],
            subsets: ['latin'],
        },
    ],
    redirects: {
        '/overview/customization/': '/setup/examples/',
    },
    integrations: [starlight({
        title: 'Passage',
        social: [
            {icon: 'github', label: 'GitHub', href: 'https://github.com/scrayosnet/passage'},
            {icon: 'discord', label: 'Discord', href: 'https://discord.gg/xZ4wbuuKZf'}
        ],
        logo: {
            src: './src/assets/logo-navbar.svg',
        },
        sidebar: [
            {
                label: 'Overview',
                items: [{ autogenerate: { directory: 'overview' } }],
            },
            {
                label: 'Setup',
                items: [{ autogenerate: { directory: 'setup' } }],
            },
            {
                label: 'Adapters',
                items: [{ autogenerate: { directory: 'adapters' } }],
            },
            {
                label: 'Advanced',
                items: [{ autogenerate: { directory: 'advanced' } }],
            },
            {
                label: 'Reference',
                items: [{ autogenerate: { directory: 'reference' } }],
                collapsed: true,
            },
        ],
        lastUpdated: true,
        routeMiddleware: './src/routeData.ts',
        customCss: [
            './src/styles/global.css',
            './src/styles/landing.css',
            './src/styles/diagrams.css',
        ],
        components: {
            Footer: './src/components/Footer.astro',
            Head: './src/components/Head.astro',
            Hero: './src/components/Hero.astro',
            PageTitle: './src/components/PageTitle.astro',
            SocialIcons: './src/components/SocialIcons.astro',
        },
        editLink: {
            baseUrl: 'https://github.com/scrayosnet/passage/edit/main/.docs/',
        },
        plugins: [starlightLlmsTxt({
            // Illustrations have no meaning as text.
            customSelectors: { all: ['.illustration'] },
        })],
    }), mermaid({
        // The colors and the font come from diagrams.css, so that they follow the theme of the page.
        theme: 'base',
        autoTheme: false,
        enableLog: false,
        mermaidConfig: {
            flowchart: {curve: 'basis', nodeSpacing: 32, rankSpacing: 56, padding: 14},
            sequence: {mirrorActors: false, messageFontSize: 14, actorFontSize: 15, noteFontSize: 14},
        },
    }), sitemap()],

    vite: {
        plugins: [tailwindcss()],
    },
});
