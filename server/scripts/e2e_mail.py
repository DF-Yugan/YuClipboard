"""End-to-end QQ mail setup: talks to /v1/mail/test, /v1/settings and /v1/history.

Reads the IMAP account from %APPDATA%\\MailAssist\\config.json (never prints the code):
  python server/scripts/e2e_mail.py            # connect + enable mail
  python server/scripts/e2e_mail.py --history  # also list the newest history rows
"""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(__file__))
from smoke2 import Device  # noqa: E402

MAILASSIST = os.path.join(os.environ.get("APPDATA", ""), "MailAssist", "config.json")


def main():
    want_history = "--history" in sys.argv
    imap = json.load(open(MAILASSIST, encoding="utf-8"))["imap"]
    dev = Device("mail-setup", "windows")
    print("enrolled", dev.enroll())

    r = dev.api("GET", "/v1/settings")
    st = r[1].get("data", {})
    print("settings before:", {k: st.get(k) for k in ("mail_enabled", "mail_user", "mail_pass_set", "mail_status")})

    st, body = dev.api("POST", "/v1/mail/test", {"user": imap["username"], "pass": imap["password"]})
    print("mail test:", st, body)

    st, body = dev.api("POST", "/v1/settings", {"mail_enabled": True})
    print("mail enabled:", st, body)

    st, body = dev.api("GET", "/v1/settings")
    st = body.get("data", {})
    print("settings after:", {k: st.get(k) for k in ("mail_enabled", "mail_user", "mail_pass_set", "mail_status")})

    if want_history:
        st, body = dev.api("GET", "/v1/history?limit=5")
        for it in body.get("data", {}).get("items", []):
            print("history:", it.get("kind"), it.get("app"), it.get("category"), it.get("summary"), it.get("code"))


if __name__ == "__main__":
    main()
