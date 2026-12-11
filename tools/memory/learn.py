"""learn.py IP N OUT: upload N generated messages (half spam), ~15 KB HTML each, as training samples; writes the CLI plan to OUT."""
import sys, json, base64, random, urllib.request
ip, N, outp = sys.argv[1], int(sys.argv[2]), sys.argv[3]; B = f'http://{ip}:8080'; H = {'Authorization': 'Basic ' + base64.b64encode(b'admin:bench-only-pw').decode()}
A = next(iter(json.load(urllib.request.urlopen(urllib.request.Request(B + '/jmap/session', headers=H)))['accounts'])); R = random.Random(5)
syl = 'ba co di fu ge ha jo ku la me ni po ra su te vi wo za шо ку ла ме ни по ра су та ви'.split()
voc = [''.join(R.choice(syl) for _ in range(R.randint(2, 4))) for _ in range(40000)]; sp, hm, co = voc[:15000], voc[15000:30000], voc[30000:]
with open(outp, 'w') as out:
    for k in range(0, N, 100):
        v = {}
        for i in range(k, min(k + 100, N)):
            s = i % 2 == 0; w = [R.choice(co if R.random() < .6 else (sp if s else hm)) for _ in range(1200)]
            body = ''.join(f'<p><a href="http://{R.choice(w)}.example/{j}">{" ".join(w[j:j+20])}</a></p>' for j in range(0, 1200, 20))
            m = f'From: {w[0]} <a@{i}.example.com>\r\nTo: bench@bench.test\r\nSubject: {" ".join(w[:5])}\r\nMessage-Id: <{i}@x.example>\r\nDate: Thu, 10 Dec 2026 18:00:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n<html><body>{body}</body></html>\r\n'
            b = json.load(urllib.request.urlopen(urllib.request.Request(f'{B}/jmap/upload/{A}/', m.encode(), {**H, 'Content-Type': 'message/rfc822'})))['blobId']
            v[f's{i}'] = {'blobId': b, 'isSpam': s, 'deleteAfterUse': False}
        out.write(json.dumps({'@type': 'create', 'object': 'SpamTrainingSample', 'value': v}) + '\n')
print('uploaded', N)
