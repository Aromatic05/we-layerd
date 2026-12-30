import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import test from 'node:test';
import vm from 'node:vm';

const source = await readFile(new URL('../we-layerd@aromatic/windowManager.js', import.meta.url), 'utf8');

class WindowStub {
    constructor({fullscreen = false, nativeWindowList = true} = {}) {
        this.fullscreen = fullscreen;
        this.above = true;
        this.minimized = false;
        this.hiddenFromWindowList = false;
        this.restoreCount = 0;
        this.signals = new Map();
        this.nextSignal = 1;
        this.lowerCount = 0;
        if (!nativeWindowList) {
            this.hide_from_window_list = undefined;
            this.show_in_window_list = undefined;
        }
    }

    connect(signal, callback) {
        const id = this.nextSignal++;
        this.signals.set(id, {signal, callback});
        return id;
    }

    connect_after(signal, callback) { return this.connect(signal, callback); }
    disconnect(id) { this.signals.delete(id); }

    emit(signal) {
        for (const handler of [...this.signals.values()]) {
            if (handler.signal === signal)
                handler.callback(this);
        }
    }

    unmake_fullscreen() { this.fullscreen = false; this.emit('notify::fullscreen'); }
    unmake_above() { this.above = false; }
    unminimize() { this.minimized = false; this.emit('notify::minimized'); }
    stick() { this.sticky = true; }
    lower() { ++this.lowerCount; }
    get_layer() { return this.layer ?? 2; }
    located_on_workspace(workspace) { return this.sticky || (this.workspace ?? 0) === workspace; }
    hide_from_window_list() { this.hiddenFromWindowList = true; }
    show_in_window_list() { this.hiddenFromWindowList = false; ++this.restoreCount; }
    get_title() { return 'Renderer'; }
    get_pid() { return 123; }
}

async function harness(windows, matches, placement = null, {hideFromActors = () => false} = {}) {
    let nextTimeout = 1;
    const timeouts = new Map();
    const GLib = {
        PRIORITY_DEFAULT: 0,
        SOURCE_REMOVE: false,
        timeout_add(_priority, _delay, callback) {
            const id = nextTimeout++;
            timeouts.set(id, callback);
            return id;
        },
        source_remove(id) { return timeouts.delete(id); },
    };
    const shellSignals = new WindowStub();
    const display = new WindowStub();
    display.list_all_windows = () => [...windows];
    // `windows` doubles as the stacking order, bottom first.
    display.sort_windows_by_stacking = list => windows.filter(window => list.includes(window));
    const context = vm.createContext({
        console: {log() {}},
        global: {
            window_manager: shellSignals,
            display,
            workspace_manager: {get_active_workspace: () => 0},
            get_window_actors: () => windows
                .filter(window => !hideFromActors(window))
                .map(window => ({get_meta_window: () => window})),
        },
    });
    const glib = new vm.SyntheticModule(['default'], function () {
        this.setExport('default', GLib);
    }, {context});
    const module = new vm.SourceTextModule(source, {context, identifier: 'windowManager.js'});
    await module.link(specifier => {
        assert.equal(specifier, 'gi://GLib');
        return glib;
    });
    await module.evaluate();
    const manager = new module.namespace.WindowManager(
        matches, window => (placement && matches(window) ? placement : null));
    manager.enable();
    return {
        manager,
        display,
        timeouts,
        flushLower() {
            const pending = [...timeouts.values()];
            timeouts.clear();
            for (const callback of pending)
                callback();
        },
        showDesktop() {
            // Mutter excludes windows hidden through its native window-list API.
            // Simulate that policy; this is not a compositor integration test.
            for (const window of windows) {
                if (!window.hiddenFromWindowList) {
                    window.minimized = true;
                    window.emit('notify::minimized');
                }
            }
        },
    };
}

test('managed fullscreen windows keep shell chrome available, including later fullscreen requests', async () => {
    const wallpaper = new WindowStub({fullscreen: true});
    const ordinary = new WindowStub({fullscreen: true});
    const shell = await harness([wallpaper, ordinary], window => window === wallpaper);
    assert.equal(wallpaper.fullscreen, false);
    assert.equal(ordinary.fullscreen, true);
    assert.equal(wallpaper.above, false);
    assert.equal(wallpaper.sticky, true);
    wallpaper.fullscreen = true;
    wallpaper.emit('notify::fullscreen');
    assert.equal(wallpaper.fullscreen, false);
    shell.flushLower();
    assert.equal(wallpaper.lowerCount, 1);
    shell.manager.disable();
});

test('show desktop excludes the renderer while minimizing ordinary windows', async () => {
    const wallpaper = new WindowStub();
    const ordinary = new WindowStub();
    const shell = await harness([wallpaper, ordinary], window => window === wallpaper);
    assert.equal(wallpaper.hiddenFromWindowList, true);
    assert.equal(ordinary.hiddenFromWindowList, false);
    shell.showDesktop();
    assert.equal(wallpaper.minimized, false);
    assert.equal(ordinary.minimized, true);
    wallpaper.hiddenFromWindowList = false;
    wallpaper.emit('shown');
    assert.equal(wallpaper.hiddenFromWindowList, true);
    shell.manager.disable();
    assert.equal(wallpaper.hiddenFromWindowList, false);
    assert.equal(wallpaper.restoreCount, 1);
    assert.equal(ordinary.restoreCount, 0);
});

test('older shells without the native hide API still enforce fullscreen and minimize recovery', async () => {
    const wallpaper = new WindowStub({fullscreen: true, nativeWindowList: false});
    const shell = await harness([wallpaper], () => true);
    assert.equal(wallpaper.fullscreen, false);
    shell.showDesktop();
    assert.equal(wallpaper.minimized, false);
    shell.manager.disable();
});

test('disable and unregister disconnect callbacks and cancel deferred lowering', async () => {
    const wallpaper = new WindowStub();
    let matches = true;
    const shell = await harness([wallpaper], () => matches);
    assert.equal(shell.timeouts.size, 1);
    matches = false;
    shell.manager.refreshMatches();
    assert.equal(wallpaper.signals.size, 0);
    assert.equal(shell.timeouts.size, 0);
    assert.equal(wallpaper.managed, null);
    assert.equal(wallpaper.hiddenFromWindowList, false);
    assert.equal(wallpaper.restoreCount, 1);
    matches = true;
    shell.manager.refreshMatches();
    assert.equal(wallpaper.hiddenFromWindowList, true);
    shell.manager.disable();
    assert.equal(wallpaper.hiddenFromWindowList, false);
    assert.equal(wallpaper.restoreCount, 2);
    assert.equal(wallpaper.signals.size, 0);
    assert.equal(shell.timeouts.size, 0);
    wallpaper.fullscreen = true;
    wallpaper.emit('notify::fullscreen');
    shell.flushLower();
    assert.equal(wallpaper.fullscreen, true);
    assert.equal(wallpaper.lowerCount, 0);
});

test('output windows are pinned to their monitor rectangle and re-pinned after moves', async () => {
    const wallpaper = new WindowStub({fullscreen: true});
    let frame = {x: 0, y: 0, width: 2560, height: 1440};
    let monitor = 0;
    const moves = [];
    wallpaper.get_frame_rect = () => frame;
    wallpaper.get_monitor = () => monitor;
    wallpaper.move_to_monitor = index => { monitor = index; };
    wallpaper.move_resize_frame = (userOp, x, y, width, height) => {
        moves.push({userOp, x, y, width, height});
        frame = {x, y, width, height};
        wallpaper.emit('position-changed');
    };
    const ordinary = new WindowStub();
    ordinary.move_resize_frame = () => assert.fail('ordinary windows must not be moved');

    const placement = {monitor: 1, x: 1080, y: 276, width: 2560, height: 1440};
    const shell = await harness([wallpaper, ordinary], window => window === wallpaper, placement);
    assert.equal(wallpaper.fullscreen, false);
    assert.equal(monitor, 1);
    assert.deepEqual(moves, [{userOp: true, x: 1080, y: 276, width: 2560, height: 1440}]);

    frame = {x: 0, y: 0, width: 2560, height: 1440};
    wallpaper.emit('position-changed');
    assert.equal(moves.length, 2);
    assert.deepEqual(frame, {x: 1080, y: 276, width: 2560, height: 1440});

    wallpaper.emit('size-changed');
    assert.equal(moves.length, 2, 'an already-pinned window is left alone');
    shell.manager.disable();
});

test('a raised renderer window is lowered synchronously, without waiting for a timer', async () => {
    const wallpaper = new WindowStub();
    const shell = await harness([wallpaper], window => window === wallpaper);
    shell.flushLower();
    const before = wallpaper.lowerCount;
    wallpaper.emit('raised');
    assert.equal(wallpaper.lowerCount, before + 1);
    assert.equal(shell.timeouts.size, 0);
    shell.manager.disable();
});

test('a renderer hidden from get_window_actors by another extension is still managed', async () => {
    const wallpaper = new WindowStub();
    // Desktop Icons NG replaces Shell.Global.get_window_actors and drops our
    // "include managed windows" argument.
    const shell = await harness([wallpaper], () => true, null, {hideFromActors: () => true});
    assert.ok(wallpaper.managed);
    shell.manager.disable();
});

// Mutter lowers a sticky window below the others on the active workspace only.
function stackable(windows, window) {
    window.lower = () => {
        ++window.lowerCount;
        windows.splice(windows.indexOf(window), 1);
        const first = windows.findIndex(other =>
            other.located_on_workspace(0) && other.get_layer() >= window.get_layer());
        windows.splice(first < 0 ? windows.length : first, 0, window);
    };
}

test('the renderer goes back below desktop icons that were lowered after it', async () => {
    const wallpaper = new WindowStub();
    const icons = new WindowStub();
    const windows = [wallpaper, icons];
    stackable(windows, wallpaper);
    const shell = await harness(windows, window => window === wallpaper);
    shell.flushLower();

    windows.reverse();
    shell.display.emit('restacked');
    assert.deepEqual(windows, [wallpaper, icons]);

    const settled = wallpaper.lowerCount;
    shell.display.emit('restacked');
    assert.equal(wallpaper.lowerCount, settled, 'a renderer already at the bottom is left alone');
    shell.manager.disable();
    assert.equal(shell.display.signals.size, 0);
});

test('windows in a lower layer do not cause endless lowering', async () => {
    const wallpaper = new WindowStub();
    const keepBelow = new WindowStub();
    keepBelow.layer = 1;
    const windows = [keepBelow, wallpaper];
    stackable(windows, wallpaper);
    const shell = await harness(windows, window => window === wallpaper);
    shell.flushLower();
    const settled = wallpaper.lowerCount;
    shell.display.emit('restacked');
    assert.equal(wallpaper.lowerCount, settled);
    shell.manager.disable();
});

test('a window on another workspace does not make two renderers swap places forever', async () => {
    const left = new WindowStub();
    const right = new WindowStub();
    const elsewhere = new WindowStub();
    elsewhere.workspace = 1;
    const icons = new WindowStub();
    const windows = [elsewhere, icons, left, right];
    stackable(windows, left);
    stackable(windows, right);
    const shell = await harness(windows, window => window === left || window === right);
    shell.flushLower();

    windows.splice(windows.indexOf(icons), 1);
    windows.splice(1, 0, icons);
    shell.display.emit('restacked');
    assert.equal(windows.indexOf(icons), 3, 'both renderers are below the icons');

    const settled = left.lowerCount + right.lowerCount;
    shell.display.emit('restacked');
    assert.equal(left.lowerCount + right.lowerCount, settled);
    shell.manager.disable();
});
