# Starts Chromium with the policy that installs the ad blocker, and waits until the blocker has set itself up. The profile it
# leaves is what each page of the TV starts from: the blocker works before the first request, and nothing is installed or fetched then.
#   profile.py <chromium> <the extension's id> <profile folder> <lists that must be on, by comma>
import json, os, select, subprocess, sys, time

chromium, ext, profile, lists = sys.argv[1:]


def start():
    global browser, to_w, from_r, sent, had
    to_r, to_w = os.pipe()
    from_r, from_w = os.pipe()
    browser = subprocess.Popen(
        ["/bin/sh", "-c", f'exec "$0" "$@" 3<&{to_r} 4>&{from_w} 2>>chromium.log', chromium, "--remote-debugging-pipe", "--no-first-run",
         "--no-sandbox", "--disable-component-extensions-with-background-pages", "--disable-gpu", "--ozone-platform=x11", "--password-store=basic", f"--user-data-dir={profile}", "about:blank"],
        pass_fds=[to_r, from_w])
    os.close(to_r), os.close(from_w)
    sent, had = 0, b""


def ask(method, params={}, session=None):
    global sent, had
    sent += 1
    m = {"id": sent, "method": method, "params": params} | ({"sessionId": session} if session else {})
    os.write(to_w, json.dumps(m).encode() + b"\0")
    until = time.time() + 5
    while time.time() < until:
        while b"\0" in had:
            one, had = had.split(b"\0", 1)
            if (one := json.loads(one)).get("id") == sent:
                return one.get("result", {})
        if select.select([from_r], [], [], 0.5)[0]:
            had += os.read(from_r, 1 << 20)
    return {}


# What it has registered with Chromium, and what it keeps for its next start.
STATE = """(async () => ({
    rulesets: (await chrome.declarativeNetRequest.getEnabledRulesets()).sort(),
    scripts: (await chrome.scripting.getRegisteredContentScripts()).map(s => s.id).sort(),
    kept: await chrome.storage.local.get(['rulesetConfig', 'filteringModeDetails']),
}))()"""


def until(what, *of):
    end = time.time() + 20
    while time.time() < end and browser.poll() is None:
        if got := what(*of):
            return got
        time.sleep(0.2)
    print(open("chromium.log").read()[-3000:])
    sys.exit(f"the ad blocker did not get ready: {what.__name__} {of}; {said}")


said = None


def attached(kind, page):
    targets = ask("Target.getTargets", {"filter": [{"type": kind}]}).get("targetInfos", [])
    ours = [t["targetId"] for t in targets if t["url"] == f"chrome-extension://{ext}/{page}"]
    return ours and ask("Target.attachToTarget", {"targetId": ours[0], "flatten": True}).get("sessionId")


def run(session, js):
    r = ask("Runtime.evaluate", {"expression": js, "awaitPromise": True, "returnByValue": True}, session)
    return None if "exceptionDetails" in r else r.get("result", {}).get("value")


def ready(session):
    global said
    said = run(session, STATE)
    return (said and set(said["rulesets"]) == set(lists.split(","))
            and {"css-specific", "css-generic-all", "scriptlets-main", "scriptlets-isolated"} <= set(said["scripts"])
            and said["kept"]["filteringModeDetails"]["complete"] == ["all-urls"]
            and said["kept"]["rulesetConfig"]["strictBlockMode"] is False)


def end():
    # A proper end, which writes everything down.
    ask("Browser.close")
    browser.wait(20)


# The first start installs it, and sets it as its own settings page would. Its managed policy is no way to: Chromium has that ready some
# seconds after a start, and the blocker would set itself up twice each time.
start()
until(lambda: run(until(attached, "service_worker", "js/background.js"), "chrome.scripting.getRegisteredContentScripts().then(s => s.length)"))
ask("Target.createTarget", {"url": f"chrome-extension://{ext}/dashboard.html"})
page = until(attached, "page", "dashboard.html")
until(lambda: run(page, "document.readyState === 'complete' && chrome.runtime.sendMessage({ what: 'getCurrentConfig' }).then(c => c.version)"))
for m in [{"what": "setStrictBlockMode", "state": False}, {"what": "setShowBlockedCount", "state": False},
          {"what": "applyRulesets", "enabledRulesets": lists.split(",")}, {"what": "setDefaultFilteringMode", "level": 3}]:
    run(page, f"chrome.runtime.sendMessage({json.dumps(m)})")
until(ready, until(attached, "service_worker", "js/background.js"))
time.sleep(1)
until(ready, until(attached, "service_worker", "js/background.js"))
end()
print(json.dumps(said))
