# HyperFloat compatibility

HyperFloat keeps the application's native window and input path. Applications
with custom captions can enter floating mode without standard minimize or
system-menu buttons. Tool windows without an application-window style remain
excluded.

Windows applications may enforce their own minimum width or height. After
placement, HyperFloat reads the accepted dimensions and uses them for later
movement. Chrome and other Chromium applications can therefore remain wider
than the selected preset. HyperFloat does not override native minimum sizes
or scale application content.

The worker checks the window's message queue with a bounded timeout before
floating and after initial placement. If the window does not respond, it
leaves the window unchanged or requests its original placement. It cannot
repair a hung application. Protected and elevated windows may refuse changes.

The Windows desktop workflow tests five disposable windows and a custom-frame
window with a native minimum. The packaged app should also be checked with
Spotify, ChatGPT, VS Code, Notion and Chrome on the user's machine. These apps
can behave differently across versions and display settings.
