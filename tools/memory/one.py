import smtplib, sys, time
from email.mime.text import MIMEText
T = {'ukr': 'Доброго дня! Ваше замовлення відправлено і буде доставлено завтра. Дякуємо за покупку у нашому магазині. ',
 'eng': 'Hello, your order has been shipped and will arrive tomorrow. Thank you for shopping with us. ', 'html': None}
ip, k = sys.argv[1:3]
for i in range(int(sys.argv[3])):
    m = MIMEText(T[k] * 5 + str(i), 'plain', 'utf-8') if T[k] else MIMEText(f'<html><body><a href="http://shop.bench-sender.test/{i}">Your order {i}</a><p>{T["eng"]*5}</p></body></html>', 'html')
    m['Subject'] = (T[k] or T['eng'])[:30] + str(i); m['From'] = f'Shop <info@shop{i}.bench-sender.test>'; m['To'] = 'bench@bench.test'; m['Message-Id'] = f'<{time.time()}@bench-sender.test>'; m['Date'] = 'Thu, 10 Dec 2026 18:00:00 +0000'
    s = smtplib.SMTP(ip, 25, local_hostname='mail.bench-client.org', timeout=60); s.sendmail(f'info@shop{i}.bench-sender.test', ['bench@bench.test'], m.as_bytes()); s.quit()
