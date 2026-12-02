"""把一封测试邮件发到 QQ 邮箱（本机直连 smtp.qq.com 自投递）。

用法：python server/scripts/send_mail.py "验证码 661234" 
授权码从 MailAssist 的 config.json 里读，和 e2e_mail.py 用同一个来源。
"""

import json
import pathlib
import smtplib
import sys
from email.mime.text import MIMEText

CFG = pathlib.Path.home() / "AppData/Roaming/MailAssist/config.json"


def main() -> None:
    text = sys.argv[1] if len(sys.argv) > 1 else "验证码 661234"
    cfg = json.loads(CFG.read_text("utf-8"))
    from_addr = cfg["imap"]["username"]
    passwd = cfg["imap"]["password"]
    msg = MIMEText(text, "plain", "utf-8")
    msg["Subject"] = "测试 验证码"
    msg["From"] = from_addr
    msg["To"] = from_addr
    with smtplib.SMTP_SSL("smtp.qq.com", 465, timeout=20) as smtp:
        smtp.login(from_addr, passwd)
        smtp.send_message(msg)
    print("mail sent", text)


if __name__ == "__main__":
    main()
