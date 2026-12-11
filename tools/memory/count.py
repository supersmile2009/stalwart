import imaplib, ssl, sys
m = imaplib.IMAP4_SSL(sys.argv[1], 993, ssl_context=ssl._create_unverified_context()); m.login('bench@bench.test', 'Bench-only-pw-7731')
print({f.split(b'"')[-2].decode(): m.select(b'"'+f.split(b'"')[-2]+b'"', readonly=True)[1][0].decode() for f in m.list()[1]})
