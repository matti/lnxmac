import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const IFACE_XML = `
<node>
  <interface name="io.github.matti.Lnxmac">
    <method name="FocusedWindow">
      <arg type="s" direction="out" name="wm_class"/>
      <arg type="s" direction="out" name="title"/>
    </method>
    <signal name="FocusChanged">
      <arg type="s" name="wm_class"/>
      <arg type="s" name="title"/>
    </signal>
  </interface>
</node>
`;

const DBUS_PATH = '/io/github/matti/Lnxmac';

export default class LnxmacExtension extends Extension {
    enable() {
        this._dbus = Gio.DBusExportedObject.wrapJSObject(IFACE_XML, this);
        this._dbus.export(Gio.DBus.session, DBUS_PATH);
        this._focusId = global.display.connect('notify::focus-window', () => {
            this._emitFocus();
        });
        this._emitFocus();
    }

    disable() {
        if (this._focusId) {
            global.display.disconnect(this._focusId);
            this._focusId = 0;
        }
        if (this._dbus) {
            this._dbus.unexport();
            this._dbus = null;
        }
    }

    FocusedWindow() {
        const win = global.display.focus_window;
        if (!win)
            return ['', ''];
        return [win.get_wm_class() ?? '', win.get_title() ?? ''];
    }

    _emitFocus() {
        if (!this._dbus)
            return;
        const [wmClass, title] = this.FocusedWindow();
        this._dbus.emit_signal(
            'FocusChanged',
            new GLib.Variant('(ss)', [wmClass, title])
        );
    }
}
