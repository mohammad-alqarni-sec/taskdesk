<div align="center">

<img src="assets/taskdesk-icon.png" width="128" alt="أيقونة TaskDesk">

# TaskDesk

لوحة مهام خفيفة تعيش على سطح مكتب ويندوز.

<a href="README.md"><img src="docs/images/lang-en-off.svg" height="34" alt="English"></a><img src="docs/images/lang-ar-on.svg" height="34" alt="العربية (الحالية)">

[![Build](https://github.com/mohammad-alqarni-sec/taskdesk/actions/workflows/build.yml/badge.svg)](https://github.com/mohammad-alqarni-sec/taskdesk/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/mohammad-alqarni-sec/taskdesk?color=2F81F7)](https://github.com/mohammad-alqarni-sec/taskdesk/releases/latest)
![Windows 11](https://img.shields.io/badge/Windows-11-0078D4)
[![License: MIT](https://img.shields.io/badge/License-MIT-78B47C)](LICENSE)

</div>

![لوحة المهام بثلاث خانات](docs/images/board.png)

<div dir="rtl">

تظهر مهامك مع سطح المكتب، وتختفي اللوحة من طريقك إذا فتحت أي برنامج. البرنامج ملف واحد حجمه قرابة 3 ميغابايت، مكتوب بلغة رست. مهامك تبقى على جهازك: لا حساب ولا سحابة ولا تتبّع.

## التثبيت

1. نزّل ملف الحزمة المضغوط من [آخر إصدار](https://github.com/mohammad-alqarni-sec/taskdesk/releases/latest) وفك ضغطه.
2. افتح PowerShell داخل المجلد وشغّل الأمر التالي.

</div>

```powershell
powershell -ExecutionPolicy Bypass -File .\Install-TaskDesk.ps1 -AddToPath
```

<div dir="rtl">

يتثبّت لحسابك فقط ولا يحتاج صلاحيات مدير. وتقدر تشغّل البرنامج مباشرة بدون تثبيت.

> **ملاحظة:** البرنامج غير موقّع رقميًا حاليًا، فقد يعرض ويندوز تحذيرًا أول مرة. تقدر تقارن الملف ببصمته المنشورة مع الإصدار.

## المزايا

- **ثلاث خانات** للمطلوب والجاري والمنتهي. انقل المهام بينها بالسحب أو من لوحة المفاتيح.
- **إضافة سريعة من أي مكان** بالاختصار `Ctrl+Alt+T`
- **مواعيد وتذكيرات وتقويم** مع إشعارات ويندوز.
- **روابط** لملف أو مجلد أو صفحة ويب في أي مهمة.
- **بحث** في المهام والأرشيف والسلة.
- **مهام بالعربي والإنجليزي.** الواجهة بالإنجليزية، والنص العربي يُقرأ بترتيبه الصحيح.
- **تراجع ونسخ احتياطية تلقائية**، ويحتفظ بنسخة من آخر سبعة أيام فيها تغييرات.
- **ربط المساعدات الذكية بضغطة زر** من الإعدادات: Claude Code وتطبيق Claude وCodex وAntigravity وGitHub Copilot وCursor وGemini CLI. وغيرها بنسخ الإعداد ولصقه.
- **سطر أوامر وبروتوكول MCP** للسكربتات ولأي مساعد آخر.

</div>

![سحب مهمة إلى خانة أخرى](docs/images/drag.png)

<table>
<tr>
<td width="50%"><img src="docs/images/calendar.png" alt="لوحة التقويم"></td>
<td width="50%"><img src="docs/images/details.png" alt="تفاصيل المهمة"></td>
</tr>
<tr>
<td><img src="docs/images/search.png" alt="لوحة البحث"></td>
<td><img src="docs/images/settings.png" alt="لوحة الإعدادات"></td>
</tr>
</table>

<div dir="rtl">

## متى تظهر

| الوضع | السلوك |
| --- | --- |
| مع سطح المكتب، وهو الافتراضي (Desktop only) | تظهر مع سطح المكتب وتختفي إذا فتحت برنامجًا |
| فوق البرامج (On top) | تبقى فوق النوافذ، ويمكن تمرير النقرات عبرها |
| يدوي (Manual) | تُغلق بالكامل إذا غادرت سطح المكتب |

وتقدر تطويها إلى شريط صغير فيه العدادات.

</div>

<img src="docs/images/collapsed.png" width="560" alt="اللوحة مطوية إلى شريط صغير">

<div dir="rtl">

## خفيفة على الذاكرة

| القياس على ويندوز 11 | النتيجة |
| --- | --- |
| الذاكرة الخاصة وهي ظاهرة | <span dir="ltr">9.3 MiB</span> |
| الذاكرة الخاصة وهي مخفية | <span dir="ltr">1.6 MiB</span> |
| المعالج وقت الخمول | <span dir="ltr">0.0 %</span> |
| حجم البرنامج | <span dir="ltr">2.9 MiB</span> |

افتراضيًا تنتهي عملية النافذة بعد خمس ثوانٍ من الاختفاء، ويبقى مراقب صغير يعيدها. العودة أخذت قرابة 1.4 ثانية على جهاز مشغول. إذا تبغاها فورية دائمًا، زد المهلة من الإعدادات.

## سطر الأوامر والمساعدات الذكية

</div>

```powershell
taskdesk add "Organize files" --due 2027-01-15
taskdesk list --json
taskdesk finish 12
taskdesk summary --week
```

<div dir="rtl">

لربط مساعد، افتح الإعدادات وشغّل زره تحت قسم AI assistants، ثم أعد تشغيل المساعد. يشغّل المساعد خادم MCP محليًا عند الحاجة فقط. المساعد ما يقدر يحذف مهمة نهائيًا ولا يسجّل تغييراته باسمك.

## الخصوصية

كل شيء محفوظ على جهازك في المجلد التالي، والبرنامج لا يفتح أي اتصال بالإنترنت. إذا ربطت مساعدًا سحابيًا، فالمساعد نفسه يرسل المهام التي يقرأها إلى مزوّده.

</div>

```text
%LOCALAPPDATA%\TaskDesk
```

<div dir="rtl">

## قبل ما تستخدمه

- البرنامج مجرّب على ويندوز 11 بشاشة واحدة. تعدد الشاشات مختبر بالمحاكاة فقط، وويندوز 10 غير مجرّب.
- لا توجد مزامنة بين الأجهزة. انقل مهامك بالتصدير والاستيراد.

## الأدلة

| الدليل | المحتوى |
| --- | --- |
| [دليل الاستخدام](docs/USER-GUIDE.ar.md) | الشاشة والاختصارات والنسخ الاحتياطية والإزالة |
| [سطر الأوامر، بالإنجليزية](docs/CLI.md) | كل الأوامر والخيارات ورموز الخروج |
| [ربط المساعدات](docs/AI-INTEGRATION.ar.md) | إعداد المساعدات الذكية |
| [البنية، بالإنجليزية](docs/ARCHITECTURE.md) | طريقة بناء البرنامج |

## البناء من المصدر

يلزم Rust المستقر مع أدوات MSVC وحزمة تطوير ويندوز.

</div>

```powershell
cargo build --release
```

```powershell
cargo test
```

<div dir="rtl">

## الرخصة

البرنامج برخصة [MIT](LICENSE). المكوّنات المضمّنة ورخصها في [ملف الإشعارات](THIRD_PARTY_NOTICES.md).

</div>
