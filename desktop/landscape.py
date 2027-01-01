"""Landscape Desktop native entry point."""
from pathlib import Path
import queue
import sys
import threading
import tkinter as tk
from tkinter import messagebox, ttk
import webbrowser

import connections as api
from runtime import data_dir, install
from store import Store
from updates import update


PALETTES = {
    "Light": ("#f5f6f8", "#ffffff", "#111827", "#5f6878", "#c2410c", "#ffffff", "#0f1217", "#e7e9ee"),
    "Dark": ("#0b0d11", "#13161c", "#eef1f5", "#959eac", "#ff8a4c", "#1a0d06", "#08090c", "#22272f"),
}
VSIX = "https://marketplace.visualstudio.com/_apis/public/gallery/publishers/agentscript/vsextensions/foxx/latest/vspackage"


class App:
    def __init__(self, root, store):
        self.root, self.store = root, store
        self.account = self.task = None
        self.pending = False
        self.crane = ""
        self.results = queue.Queue()
        self.notifications = {}
        self.root.title("Landscape Desktop")
        self.root.geometry("1120x760")
        self.root.minsize(790, 550)
        self.logo = tk.PhotoImage(file=str(Path(__file__).with_name("logo.png")))
        self.root.iconphoto(True, self.logo)
        dpi = self.root.winfo_fpixels("1i")
        size = min((40, 80, 120), key=lambda pixels: abs(pixels - 40 * dpi / 96))
        self.mark = tk.PhotoImage(file=str(Path(__file__).with_name(f"mark-{size}.png")))
        self.theme("Light")
        self.login()
        self.poll()

    def theme(self, name):
        self.theme_name = name
        self.bg, self.panel, self.ink, self.muted, self.accent, self.onaccent, self.rail, self.line = PALETTES[name]
        self.root.configure(bg=self.bg)
        self.root.option_add("*Font", "TkDefaultFont")
        self.root.option_add("*Entry.background", self.panel)
        self.root.option_add("*Entry.foreground", self.ink)
        self.root.option_add("*Entry.insertBackground", self.ink)
        style = ttk.Style(self.root)
        style.theme_use("clam")
        style.configure("TCombobox", fieldbackground=self.panel, background=self.panel, foreground=self.ink,
                        arrowcolor=self.muted, bordercolor=self.line, lightcolor=self.line, darkcolor=self.line,
                        padding=6)
        style.map("TCombobox", fieldbackground=[("readonly", self.panel)],
                  foreground=[("readonly", self.ink)])
        style.configure("TNotebook", background=self.panel, borderwidth=0)
        style.configure("TNotebook.Tab", background=self.bg, foreground=self.muted, padding=(12, 8))
        style.map("TNotebook.Tab", background=[("selected", self.panel)],
                  foreground=[("selected", self.ink)])

    def clear(self):
        notification = self.notifications.pop(self.root, None)
        if notification:
            frame, timer = notification
            self.root.after_cancel(timer)
            if frame.winfo_exists():
                frame.destroy()
        for child in self.root.winfo_children():
            child.destroy()

    def label(self, parent, text, size=11, color=None, bold=False):
        return tk.Label(parent, text=text, bg=parent["bg"], fg=color or self.ink,
                        font=("Segoe UI", size, "bold" if bold else "normal"), anchor="w")

    def button(self, parent, text, command, primary=False, rail=False):
        return tk.Button(parent, text=text, command=command, cursor="hand2", relief="flat",
                         padx=13, pady=8, font=("Segoe UI", 10, "bold" if primary else "normal"),
                         highlightthickness=0 if primary or rail else 1,
                         highlightbackground=self.line, highlightcolor=self.line,
                         bg=self.accent if primary else "#1a1e26" if rail else self.panel,
                         fg=self.onaccent if primary else "#e6e9ef" if rail else self.ink,
                         activebackground=self.accent if primary else self.line,
                         activeforeground=self.onaccent if primary else self.ink, bd=0)

    def notify(self, message, parent=None, kind="error"):
        parent = parent or self.root
        previous = self.notifications.pop(parent, None)
        if previous:
            frame, timer = previous
            parent.after_cancel(timer)
            if frame.winfo_exists():
                frame.destroy()
        color = self.accent if kind == "error" else "#16835d" if self.theme_name == "Light" else "#50c99a"
        frame = tk.Frame(parent, bg=self.panel, padx=14, pady=10,
                         highlightthickness=1, highlightbackground=self.line)
        tk.Label(frame, text="!" if kind == "error" else "✓", bg=self.panel, fg=color,
                 font=("Segoe UI", 11, "bold")).pack(side="left", padx=(0, 10))
        tk.Label(frame, text=message, bg=self.panel, fg=self.ink, font=("Segoe UI", 10),
                 justify="left", wraplength=500).pack(side="left")
        frame.place(relx=.5, rely=.97, anchor="s")
        timer = parent.after(4200, lambda: self.dismiss_notification(parent, frame))
        self.notifications[parent] = (frame, timer)

    def dismiss_notification(self, parent, frame):
        current = self.notifications.get(parent)
        if current and current[0] is frame:
            self.notifications.pop(parent, None)
            if frame.winfo_exists():
                frame.destroy()

    def work(self, action, success, failure=None):
        if self.pending:
            self.notify("Please wait for the current request to finish.")
            return
        self.pending = True
        self.root.configure(cursor="watch")
        def run():
            try:
                value = action()
                self.results.put((success, value))
            except Exception as error:
                message = str(error) if isinstance(error, (ValueError, RuntimeError)) else f"Request failed ({type(error).__name__}). Check the connection and try again."
                self.results.put((failure or self.error, message))
        threading.Thread(target=run, daemon=True).start()

    def poll(self):
        try:
            callback, result = self.results.get_nowait()
        except queue.Empty:
            pass
        else:
            self.pending = False
            self.root.configure(cursor="")
            callback(result)
        self.root.after(80, self.poll)

    def error(self, message):
        self.notify(message)

    def google(self):
        self.work(api.google_login, lambda info: self.enter(self.store.google(info)))

    def login(self, register=False):
        self.clear()
        self.account = self.task = None
        toggle = "Switch to dark mode" if self.theme_name == "Light" else "Switch to light mode"
        self.button(self.root, toggle, self.toggle_login_theme).place(relx=.98, rely=.035, anchor="ne")
        box = tk.Frame(self.root, bg=self.panel, padx=42, pady=34,
                       highlightthickness=1, highlightbackground=self.line)
        box.place(relx=.5, rely=.5, anchor="center")
        brand = tk.Frame(box, bg=self.panel)
        brand.pack(fill="x", pady=(0, 12))
        tk.Label(brand, image=self.mark, bg=self.panel).pack(side="left")
        self.label(brand, "Landscape", 15, bold=True).pack(side="left", padx=10)
        self.label(box, "Create your account" if register else "Sign in",
                   24, bold=True).pack(anchor="w", pady=(6, 12))
        if api.google_client_path().is_file():
            self.button(box, "Continue with Google", self.google).pack(fill="x", pady=(0, 10))
            tk.Frame(box, height=1, bg=self.line).pack(fill="x", pady=8)
        fields = []
        for title in ["Name", "Password"]:
            self.label(box, title).pack(anchor="w", pady=(12, 3))
            entry = tk.Entry(box, width=38, show="•" if fields else "", relief="flat",
                             highlightthickness=1, highlightbackground=self.line,
                             highlightcolor=self.accent, font=("Segoe UI", 11))
            entry.pack(fill="x", ipady=8)
            fields.append(entry)
        if register:
            self.label(box, "Use a password with at least 12 characters.", 9, self.muted).pack(anchor="w", pady=(8, 0))

        def submit():
            if self.pending:
                return
            try:
                self.enter(self.store.password(fields[0].get(), fields[1].get(), register))
            except ValueError as error:
                self.error(str(error))
        fields[1].bind("<Return>", lambda _: submit())
        self.button(box, "Create account" if register else "Sign in", submit, primary=True).pack(fill="x", pady=(18, 6))
        self.button(box, "Back to sign in" if register else "Create a local account",
                    lambda: self.login(not register)).pack(fill="x")
        fields[0].focus_set()

    def toggle_login_theme(self):
        self.theme("Dark" if self.theme_name == "Light" else "Light")
        self.login()

    def toggle_theme(self):
        profile = self.store.profile(self.account)
        name = "Dark" if self.theme_name == "Light" else "Light"
        try:
            self.store.update(self.account, profile["name"], name, profile["instructions"])
        except ValueError as error:
            return self.error(str(error))
        self.workspace(self.task)

    def enter(self, account):
        self.account = account
        self.workspace(None)

    def workspace(self, task):
        self.task = task
        self.clear()
        profile = self.store.profile(self.account)
        self.theme(profile["theme"])
        rail = tk.Frame(self.root, bg=self.rail, width=234, padx=14, pady=18)
        rail.pack(side="left", fill="y")
        rail.pack_propagate(False)
        brand = tk.Frame(rail, bg=self.rail)
        brand.pack(fill="x", pady=(0, 22))
        tk.Label(brand, image=self.mark, bg=self.rail).pack(side="left")
        self.label(brand, "Landscape", 16, "#e6e9ef", True).pack(side="left", padx=8)
        self.button(rail, "+   Create task", lambda: self.workspace(None), primary=True).pack(fill="x")
        self.label(rail, "Recent tasks", 10, "#949cab", True).pack(anchor="w", pady=(24, 6))
        recent = tk.Listbox(rail, bg=self.rail, fg="#e6e9ef", relief="flat", bd=0, activestyle="none",
                            selectbackground="#2a2f39", highlightthickness=0, exportselection=False,
                            font=("Segoe UI", 10))
        recent.pack(fill="both", expand=True)
        tasks = list(self.store.recent(self.account))
        for i, item in enumerate(tasks):
            recent.insert("end", item["title"])
            if item["id"] == task:
                recent.selection_set(i)
        recent.bind("<<ListboxSelect>>", lambda _: self.workspace(tasks[recent.curselection()[0]]["id"]) if recent.curselection() else None)
        self.button(rail, "◉   " + profile["name"], self.profile, rail=True).pack(fill="x")
        main = tk.Frame(self.root, bg=self.bg, padx=24, pady=16)
        main.pack(fill="both", expand=True)
        top = tk.Frame(main, bg=self.bg)
        top.pack(fill="x")
        theme_label = "Switch to dark mode" if self.theme_name == "Light" else "Switch to light mode"
        self.button(top, theme_label, self.toggle_theme).pack(side="right", padx=(5, 0))
        self.button(top, "Download extension ↗", lambda: webbrowser.open(VSIX)).pack(side="right", padx=3)
        self.button(top, "Open in VS Code", lambda: webbrowser.open("vscode:extension/agentscript.foxx")).pack(side="right")
        history = self.store.messages(self.account, task)
        title = next((r["title"] for r in tasks if r["id"] == task), "Create task")
        self.label(main, title, 20, bold=True).pack(anchor="w", pady=(24, 12))
        self.chatlog = tk.Text(main, wrap="word", bg=self.panel, fg=self.ink, relief="flat",
                               font=("Segoe UI", 11), highlightthickness=1, highlightbackground=self.line,
                               padx=16, pady=14)
        self.chatlog.pack(fill="both", expand=True)
        self.chatlog.tag_configure("heading", foreground=self.accent, spacing1=12,
                                   font=("Segoe UI", 10, "bold"))
        self.chatlog.tag_configure("body", foreground=self.ink, spacing1=2, spacing3=14)
        for m in history:
            who = {"user": "You", "assistant": m["provider"], "error": "Delivery error"}[m["role"]]
            self.chatlog.insert("end", f"{who}  ·  {m['model']}  ·  {m['created']} UTC\n", "heading")
            self.chatlog.insert("end", m["body"] + "\n\n", "body")
        self.chatlog.config(state="disabled")
        self.chatlog.see("end")
        composer = tk.Frame(main, bg=self.panel, padx=12, pady=10, highlightthickness=1, highlightbackground=self.line)
        composer.pack(fill="x", pady=(12, 2))
        self.label(composer, "Message", 10, self.muted).pack(anchor="w")
        prompt = tk.Text(composer, height=3, wrap="word", bg=self.panel, fg=self.ink, insertbackground=self.ink,
                         font=("Segoe UI", 12), relief="flat", highlightthickness=0)
        prompt.pack(fill="x", pady=6)
        bar = tk.Frame(composer, bg=self.panel)
        bar.pack(fill="x")
        provider = ttk.Combobox(bar, width=10, values=list(api.MODELS), state="readonly")
        provider.set(history[-1]["provider"] if history else "ChatGPT")
        provider.pack(side="left")
        model = ttk.Combobox(bar, width=20, values=api.MODELS[provider.get()])
        model.set(history[-1]["model"] if history else api.MODELS[provider.get()][0])
        model.pack(side="left", padx=5)
        def models(_):
            model.configure(values=api.MODELS[provider.get()])
            model.current(0)
        provider.bind("<<ComboboxSelected>>", models)
        def send():
            if self.pending:
                return
            agent, selected, body = provider.get(), model.get().strip(), prompt.get("1.0", "end").strip()
            if not body or not selected:
                return
            owner = self.account
            tid = self.store.append(owner, task, "user", body, agent, selected)
            messages = self.store.messages(owner, tid)
            self.workspace(tid)
            def finish(role, result):
                self.store.append(owner, tid, role, result or "The provider returned no text.", agent, selected)
                if self.account == owner and self.task == tid:
                    draft = self.prompt.get("1.0", "end-1c")
                    self.workspace(tid)
                    self.prompt.insert("1.0", draft)
                    if role == "error":
                        self.notify(result)
            self.work(lambda: api.chat(owner, agent, selected, messages, profile["instructions"]),
                      lambda result: finish("assistant", result), lambda error: finish("error", error))
        self.prompt = prompt
        self.button(bar, "Send ↑", send, primary=True).pack(side="right")
        prompt.bind("<Control-Return>", lambda _: (send(), "break")[1])
        answers = [m["body"] for m in history if m["role"] == "assistant"]
        if answers:
            menu = tk.Menubutton(top, text="Share reply ▾", bg=self.panel, fg=self.ink, relief="flat", padx=8)
            choices = tk.Menu(menu, tearoff=False)
            for name in ("Slack", "WhatsApp", "Microsoft Teams"):
                choices.add_command(label=name, command=lambda n=name: self.work(
                    lambda: api.share(self.account, n, answers[-1]), lambda _: self.notify("Reply sent.", kind="success")))
            menu.configure(menu=choices)
            menu.pack(side="left")
        prompt.focus_set()

    def profile(self):
        owner = self.account
        user = self.store.profile(owner)
        pop = tk.Toplevel(self.root)
        pop.title("Landscape · Profile")
        pop.transient(self.root)
        pop.grab_set()
        pop.geometry("510x510")
        book = ttk.Notebook(pop)
        book.pack(fill="both", expand=True, padx=12, pady=12)
        general = tk.Frame(book, bg=self.panel, padx=18, pady=16)
        links = tk.Frame(book, bg=self.panel, padx=18, pady=12)
        book.add(general, text="Profile & personalization")
        book.add(links, text="Integrations")
        self.label(general, user["email"] or "Local account  ·  " + owner[6:], color=self.muted).pack(anchor="w")
        self.label(general, self.crane, 10, self.muted).pack(anchor="w")
        self.label(general, "Display name").pack(anchor="w", pady=(16, 2))
        name = tk.Entry(general)
        name.insert(0, user["name"])
        name.pack(fill="x")
        self.label(general, "Theme").pack(anchor="w", pady=(12, 2))
        theme = ttk.Combobox(general, state="readonly", values=list(PALETTES))
        theme.set(user["theme"])
        theme.pack(anchor="w")
        self.label(general, "Instructions for your model").pack(anchor="w", pady=(12, 2))
        notes = tk.Text(general, height=4, wrap="word", bg=self.bg, fg=self.ink, insertbackground=self.ink)
        notes.insert("1.0", user["instructions"])
        notes.pack(fill="x")
        def save():
            try:
                self.store.update(owner, name.get(), theme.get(), notes.get("1.0", "end-1c"))
            except ValueError as error:
                return self.error(str(error))
            pop.destroy()
            self.workspace(self.task)
            self.notify("Profile changes saved.", kind="success")
        self.button(general, "Save changes", save, primary=True).pack(anchor="w", pady=10)
        self.button(general, "Sign out", lambda: self.login() if not self.pending else self.error("Wait for the current request to finish.")).pack(anchor="w")
        for category, names in [("Agent providers", api.MODELS), ("Messaging", ["Slack", "WhatsApp", "Microsoft Teams"])]:
            self.label(links, category, 13, bold=True).pack(anchor="w", pady=(9, 4))
            for service in names:
                self.button(links, service, lambda s=service: self.connection(pop, s)).pack(fill="x", pady=1, ipady=0)

    def connection(self, parent, service):
        if service == "Copilot":
            self.notify("Landscape uses your native Copilot CLI session. Install GitHub Copilot CLI, then run copilot login.",
                        parent=parent, kind="success")
            return
        dialog = tk.Toplevel(parent)
        dialog.title(service)
        dialog.transient(parent)
        dialog.grab_set()
        form = tk.Frame(dialog, bg=self.panel, padx=24, pady=18)
        form.pack(fill="both", expand=True)
        try:
            existing = api.credentials(self.account, service)
        except Exception:
            dialog.destroy()
            return self.error("Unlock your system credential store and try again.")
        fields = []
        for i, field in enumerate(api.FIELDS[service]):
            self.label(form, field).pack(anchor="w", pady=(9, 2))
            entry = tk.Entry(form, show="•" if i == 0 else "", width=40)
            entry.insert(0, existing[i] if i < len(existing) else "")
            entry.pack()
            fields.append(entry)
        def save(disconnect=False):
            values = [] if disconnect else [e.get().strip() for e in fields]
            try:
                if values:
                    api.validate(service, values)
                api.credentials(self.account, service, values)
            except ValueError as error:
                return self.notify(str(error), parent=dialog)
            except Exception:
                return self.notify("Could not save to the system credential store.", parent=dialog)
            dialog.destroy()
            parent.grab_set()
            self.notify("Connection saved.", kind="success")
        self.button(form, "Save connection", save, primary=True).pack(fill="x", pady=9)
        if existing:
            self.button(form, "Disconnect", lambda: save(True)).pack(fill="x")


if __name__ == "__main__":
    if sys.platform == "win32":
        import ctypes
        ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    root = tk.Tk()
    root.withdraw()
    try:
        if "--smoke-test" in sys.argv:
            app = App(root, Store(":memory:"))
            app.login(register=True)
            app.login()
            app.enter(app.store.password("smoke", "one-time smoke password", True))
            app.toggle_theme()
            if app.store.profile(app.account)["theme"] != "Dark":
                raise RuntimeError("Dark theme did not persist.")
            app.notify("Theme notification")
            app.toggle_theme()
            app.notify("Smoke test notification")
            app.profile()
            root.update_idletasks()
            root.destroy()
            sys.exit(0)
        installed = install()
        app = App(root, Store(data_dir() / "desktop.sqlite3"))
        app.crane = f"Crane {installed} · checking for updates"
        def check_release():
            try:
                app.crane = "Crane " + update(installed)
            except Exception:
                app.crane = f"Crane {installed} · update check unavailable"
        threading.Thread(target=check_release, daemon=True).start()
    except Exception as error:
        if "--smoke-test" in sys.argv:
            raise
        messagebox.showerror("Landscape setup", str(error), parent=root)
        sys.exit(1)
    root.deiconify()
    root.mainloop()

