# توقيع الإصدار — Signed release

بوابة النشر الموقّع جاهزة كباتش لكن دفعها اترفض: حساب الدفع ما عندوش
صلاحية `workflow` لتعديل `.github/workflows/ci.yml`. البوابة: أول خطوة
في وظيفة `release` تقف بخطأ واضح لو أسرار التوقيع مش موجودة وما تنشرش
حاجة؛ CI العادي بيشتغل من غيرها. تتفعّل لما المالك يضيف الباتش بنفسه
أو يدي صلاحية workflow.

## الأسرار المطلوبة من المالك (GitHub → Settings → Secrets → Actions)

- `ANDROID_KEYSTORE_BASE64` — ملف keystore بصيغة base64
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD`
- `WINDOWS_CERT_BASE64` — شهادة توقيع كود Windows بصيغة base64
- `WINDOWS_CERT_PASSWORD`

المفاتيح وكلمات السر ما بتتحطش في الريبو أبدًا. بعد إضافة الأسرار،
لسه لازم توصيل التوقيع نفسه في بناء Android (keystore.properties +
signingConfigs) وWindows (signtool) وتجربته على جهاز حقيقي قبل أول
نشر موقّع — البوابة دي بتمنع النشر الغلط، مش بتوقّع لوحدها.
