import imaplib, ssl, sys, time
m = imaplib.IMAP4_SSL(sys.argv[1], 993, ssl_context=ssl._create_unverified_context(), timeout=None if sys.argv[2] == 'hold' else 3)
m.login('bench@bench.test', 'Bench-only-pw-7731')
if sys.argv[2] == 'hold': m.select('INBOX', readonly=True); m.send(b'a1 IDLE\r\n'); time.sleep(3600)
m.logout()
