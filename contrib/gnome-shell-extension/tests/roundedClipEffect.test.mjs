import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import test from 'node:test';
import vm from 'node:vm';

const source = await readFile(new URL('../we-layerd@aromatic/roundedClipEffect.js', import.meta.url), 'utf8');

function makeActorAndTexture() {
    const texture = {
        get_width: () => 200,
        get_height: () => 100,
    };
    const actor = {
        get_resource_scale: () => 2,
        get_paint_volume: () => null,
        get_allocation_box: () => ({x1: 10, y1: 20, x2: 110, y2: 70}),
    };
    return {actor, texture};
}

async function loadRoundedClipEffect({hasShellGlslEffect}) {
    const snippets = [];
    const Cogl = {
        SnippetHook: {FRAGMENT: 'FRAGMENT'},
        Snippet: {
            new(hook, declarations, code) {
                const snippet = {hook, declarations, code};
                snippets.push(snippet);
                return snippet;
            },
        },
    };

    const {actor, texture} = makeActorAndTexture();

    class BaseMockEffect {
        constructor() {
            this.uniformCalls = [];
            this.snippetCalls = [];
            this.paintTargetCalls = 0;
        }

        get_texture() { return texture; }
        get_actor() { return actor; }
        vfunc_paint_target() { this.paintTargetCalls++; }
    }

    class ShellGLSLEffect extends BaseMockEffect {
        static supportedVfuncs = new Set(['vfunc_build_pipeline', 'vfunc_paint_target']);

        add_glsl_snippet(hook, declarations, code, isReplace) {
            this.snippetCalls.push({hook, declarations, code, isReplace});
        }

        get_uniform_location(name) {
            return `loc:${name}`;
        }

        set_uniform_float(location, nComponents, values) {
            assert.equal(typeof location, 'string');
            assert.ok(location.startsWith('loc:'), `expected uniform location, got ${location}`);
            this.uniformCalls.push({location, nComponents, values});
        }
    }

    class ClutterShaderEffect extends BaseMockEffect {
        static supportedVfuncs = hasShellGlslEffect
            ? new Set(['vfunc_get_static_shader_source', 'vfunc_paint_target'])
            : new Set(['vfunc_get_static_snippet', 'vfunc_paint_target']);

        set_uniform_float(name, nComponents, values) {
            assert.ok(!hasShellGlslEffect, 'GNOME <= 50 Clutter.ShaderEffect does not expose name-based set_uniform_float');
            this.uniformCalls.push({name, nComponents, values});
        }
    }

    const GObject = {
        registerClass(klass) {
            const parent = Object.getPrototypeOf(klass);
            const supported = parent?.supportedVfuncs ?? new Set();
            for (const prop of Object.getOwnPropertyNames(klass.prototype)) {
                if (prop.startsWith('vfunc_') && !supported.has(prop)) {
                    throw new Error(`Could not find definition of virtual function ${prop.slice(6)}`);
                }
            }
            return klass;
        },
    };

    const Clutter = {ShaderEffect: ClutterShaderEffect};
    const Shell = hasShellGlslEffect ? {GLSLEffect: ShellGLSLEffect} : {};

    const context = vm.createContext({});
    const modules = new Map([
        ['gi://Clutter', Clutter],
        ['gi://Cogl', Cogl],
        ['gi://GObject', GObject],
        ['gi://Shell', Shell],
    ]);

    const module = new vm.SourceTextModule(source, {context, identifier: 'roundedClipEffect.js'});
    await module.link(specifier => {
        assert.ok(modules.has(specifier), `unexpected import: ${specifier}`);
        const exported = modules.get(specifier);
        return new vm.SyntheticModule(['default'], function () {
            this.setExport('default', exported);
        }, {context});
    });
    await module.evaluate();

    return {
        RoundedClipEffect: module.namespace.RoundedClipEffect,
        ShellGLSLEffect,
        ClutterShaderEffect,
        snippets,
    };
}

test('GNOME 45–50 uses Shell.GLSLEffect with vfunc_build_pipeline and uniform locations', async () => {
    const {RoundedClipEffect, ShellGLSLEffect} = await loadRoundedClipEffect({hasShellGlslEffect: true});

    assert.equal(Object.getPrototypeOf(RoundedClipEffect), ShellGLSLEffect);
    assert.equal(typeof RoundedClipEffect.prototype.vfunc_build_pipeline, 'function');
    assert.equal(RoundedClipEffect.prototype.vfunc_get_static_snippet, undefined);

    const effect = new RoundedClipEffect();
    effect.vfunc_build_pipeline();
    assert.equal(effect.snippetCalls.length, 1);
    assert.equal(effect.snippetCalls[0].hook, 'FRAGMENT');
    assert.equal(effect.snippetCalls[0].isReplace, false);
    assert.match(effect.snippetCalls[0].declarations, /uniform vec4 bounds;/);
    assert.match(effect.snippetCalls[0].code, /rounded_rect_coverage/);

    effect.setBounds([10, 20, 90, 60]);
    effect.setClipRadius(12);
    effect.vfunc_paint_target(null, null);

    assert.equal(effect.paintTargetCalls, 1);
    assert.deepEqual(
        effect.uniformCalls.map(call => [call.location, call.nComponents]),
        [
            ['loc:pixel_step', 2],
            ['loc:bounds', 4],
            ['loc:clip_radius', 1],
        ]
    );
    assert.deepEqual(Array.from(effect.uniformCalls[2].values), [24]);
});

test('GNOME 51+ uses Clutter.ShaderEffect with vfunc_get_static_snippet and named uniforms', async () => {
    const {RoundedClipEffect, ClutterShaderEffect, snippets} = await loadRoundedClipEffect({hasShellGlslEffect: false});

    assert.equal(Object.getPrototypeOf(RoundedClipEffect), ClutterShaderEffect);
    assert.equal(typeof RoundedClipEffect.prototype.vfunc_get_static_snippet, 'function');
    assert.equal(RoundedClipEffect.prototype.vfunc_build_pipeline, undefined);

    const effect = new RoundedClipEffect();
    const snippet = effect.vfunc_get_static_snippet();
    assert.equal(snippets.length, 1);
    assert.equal(snippet.hook, 'FRAGMENT');
    assert.match(snippet.declarations, /uniform vec4 bounds;/);
    assert.match(snippet.code, /rounded_rect_coverage/);

    effect.setBounds([10, 20, 90, 60]);
    effect.setClipRadius(12);
    effect.vfunc_paint_target(null, null);

    assert.equal(effect.paintTargetCalls, 1);
    assert.deepEqual(
        effect.uniformCalls.map(call => [call.name, call.nComponents]),
        [
            ['pixel_step', 2],
            ['bounds', 4],
            ['clip_radius', 1],
        ]
    );
    assert.deepEqual(Array.from(effect.uniformCalls[2].values), [24]);
});
