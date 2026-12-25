//! Clean-room Wallpaper Engine SceneScript JavaScript preamble and ES-module preprocessor.
//!
//! Provides standard documented SceneScript globals (`Vec2`, `Vec3`, `WEMath`, `WEColor`,
//! `WEVector`, `createScriptProperties`, `engine`, `input`, `console`) and transforms
//! per-property ES module scripts (`import`/`export`) into isolated scope factories so
//! `scriptProperties` and top-level `let`/`var` bindings never collide across properties.

use crate::module::module_to_body;

/// Global SceneScript runtime preamble evaluated once per [`rquickjs::Context`].
pub(crate) const PREAMBLE_JS: &str = r#"
'use strict';

// Clean-room `Intl.DateTimeFormat` and locale-aware `Date.prototype.toLocale*String` polyfill
// for QuickJS so Wallpaper Engine clock/date SceneScripts honor `locales` and `options` (#93).
(function () {
    const LOCALES = {
        en: {
            weekdaysLong: ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'],
            weekdaysShort: ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'],
            weekdaysNarrow: ['S', 'M', 'T', 'W', 'T', 'F', 'S'],
            monthsLong: ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'],
            monthsShort: ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'],
            monthsNarrow: ['J', 'F', 'M', 'A', 'M', 'J', 'J', 'A', 'S', 'O', 'N', 'D'],
            am: 'AM', pm: 'PM', defaultHour12: true, order: 'mdy', sep: '/'
        },
        zh: {
            weekdaysLong: ['星期日', '星期一', '星期二', '星期三', '星期四', '星期五', '星期六'],
            weekdaysShort: ['周日', '周一', '周二', '周三', '周四', '周五', '周六'],
            weekdaysNarrow: ['日', '一', '二', '三', '四', '五', '六'],
            monthsLong: ['一月', '二月', '三月', '四月', '五月', '六月', '七月', '八月', '九月', '十月', '十一月', '十二月'],
            monthsShort: ['1月', '2月', '3月', '4月', '5月', '6月', '7月', '8月', '9月', '10月', '11月', '12月'],
            monthsNarrow: ['1', '2', '3', '4', '5', '6', '7', '8', '9', '10', '11', '12'],
            am: '上午', pm: '下午', defaultHour12: false, order: 'ymd', sep: '/', cjkYmd: true
        },
        ja: {
            weekdaysLong: ['日曜日', '月曜日', '火曜日', '水曜日', '木曜日', '金曜日', '土曜日'],
            weekdaysShort: ['日', '月', '火', '水', '木', '金', '土'],
            weekdaysNarrow: ['日', '月', '火', '水', '木', '金', '土'],
            monthsLong: ['1月', '2月', '3月', '4月', '5月', '6月', '7月', '8月', '9月', '10月', '11月', '12月'],
            monthsShort: ['1月', '2月', '3月', '4月', '5月', '6月', '7月', '8月', '9月', '10月', '11月', '12月'],
            monthsNarrow: ['1', '2', '3', '4', '5', '6', '7', '8', '9', '10', '11', '12'],
            am: '午前', pm: '午後', defaultHour12: false, order: 'ymd', sep: '/', cjkYmd: true
        },
        ko: {
            weekdaysLong: ['일요일', '월요일', '화요일', '수요일', '목요일', '금요일', '토요일'],
            weekdaysShort: ['일', '월', '화', '수', '목', '금', '토'],
            weekdaysNarrow: ['일', '월', '화', '수', '목', '금', '토'],
            monthsLong: ['1월', '2월', '3월', '4월', '5월', '6월', '7월', '8월', '9월', '10월', '11월', '12월'],
            monthsShort: ['1월', '2월', '3월', '4월', '5월', '6월', '7월', '8월', '9월', '10월', '11월', '12월'],
            monthsNarrow: ['1', '2', '3', '4', '5', '6', '7', '8', '9', '10', '11월', '12'],
            am: '오전', pm: '오후', defaultHour12: true, order: 'ymd', sep: '. '
        },
        tr: {
            weekdaysLong: ['Pazar', 'Pazartesi', 'Salı', 'Çarşamba', 'Perşembe', 'Cuma', 'Cumartesi'],
            weekdaysShort: ['Paz', 'Pzt', 'Sal', 'Çar', 'Per', 'Cum', 'Cmt'],
            weekdaysNarrow: ['P', 'P', 'S', 'Ç', 'P', 'C', 'C'],
            monthsLong: ['Ocak', 'Şubat', 'Mart', 'Nisan', 'Mayıs', 'Haziran', 'Temmuz', 'Ağustos', 'Eylül', 'Ekim', 'Kasım', 'Aralık'],
            monthsShort: ['Oca', 'Şub', 'Mar', 'Nis', 'May', 'Haz', 'Tem', 'Ağu', 'Eyl', 'Eki', 'Kas', 'Ara'],
            monthsNarrow: ['O', 'Ş', 'M', 'N', 'M', 'H', 'T', 'A', 'E', 'E', 'K', 'A'],
            am: 'ÖÖ', pm: 'ÖS', defaultHour12: false, order: 'dmy', sep: '.'
        },
        de: {
            weekdaysLong: ['Sonntag', 'Montag', 'Dienstag', 'Mittwoch', 'Donnerstag', 'Freitag', 'Samstag'],
            weekdaysShort: ['So.', 'Mo.', 'Di.', 'Mi.', 'Do.', 'Fr.', 'Sa.'],
            weekdaysNarrow: ['S', 'M', 'D', 'M', 'D', 'F', 'S'],
            monthsLong: ['Januar', 'Februar', 'März', 'April', 'Mai', 'Juni', 'Juli', 'August', 'September', 'Oktober', 'November', 'Dezember'],
            monthsShort: ['Jan.', 'Feb.', 'März', 'Apr.', 'Mai', 'Juni', 'Juli', 'Aug.', 'Sept.', 'Okt.', 'Nov.', 'Dez.'],
            monthsNarrow: ['J', 'F', 'M', 'A', 'M', 'J', 'J', 'A', 'S', 'O', 'N', 'D'],
            am: 'AM', pm: 'PM', defaultHour12: false, order: 'dmy', sep: '.'
        },
        fr: {
            weekdaysLong: ['dimanche', 'lundi', 'mardi', 'mercredi', 'jeudi', 'vendredi', 'samedi'],
            weekdaysShort: ['dim.', 'lun.', 'mar.', 'mer.', 'jeu.', 'ven.', 'sam.'],
            weekdaysNarrow: ['D', 'L', 'M', 'M', 'J', 'V', 'S'],
            monthsLong: ['janvier', 'février', 'mars', 'avril', 'mai', 'juin', 'juillet', 'août', 'septembre', 'octobre', 'novembre', 'décembre'],
            monthsShort: ['janv.', 'févr.', 'mars', 'avr.', 'mai', 'juin', 'juil.', 'août', 'sept.', 'oct.', 'nov.', 'déc.'],
            monthsNarrow: ['J', 'F', 'M', 'A', 'M', 'J', 'J', 'A', 'S', 'O', 'N', 'D'],
            am: 'AM', pm: 'PM', defaultHour12: false, order: 'dmy', sep: '/'
        },
        es: {
            weekdaysLong: ['domingo', 'lunes', 'martes', 'miércoles', 'jueves', 'viernes', 'sábado'],
            weekdaysShort: ['dom', 'lun', 'mar', 'mié', 'jue', 'vie', 'sáb'],
            weekdaysNarrow: ['D', 'L', 'M', 'X', 'J', 'V', 'S'],
            monthsLong: ['enero', 'febrero', 'marzo', 'abril', 'mayo', 'junio', 'julio', 'agosto', 'septiembre', 'octubre', 'noviembre', 'diciembre'],
            monthsShort: ['ene', 'feb', 'mar', 'abr', 'may', 'jun', 'jul', 'ago', 'sep', 'oct', 'nov', 'dic'],
            monthsNarrow: ['E', 'F', 'M', 'A', 'M', 'J', 'J', 'A', 'S', 'O', 'N', 'D'],
            am: 'a. m.', pm: 'p. m.', defaultHour12: false, order: 'dmy', sep: '/'
        },
        ru: {
            weekdaysLong: ['воскресенье', 'понедельник', 'вторник', 'среда', 'четверг', 'пятница', 'суббота'],
            weekdaysShort: ['вс', 'пн', 'вт', 'ср', 'чт', 'пт', 'сб'],
            weekdaysNarrow: ['В', 'П', 'В', 'С', 'Ч', 'П', 'С'],
            monthsLong: ['январь', 'февраль', 'март', 'апрель', 'май', 'июнь', 'июль', 'август', 'сентябрь', 'октябрь', 'ноябрь', 'декабрь'],
            monthsShort: ['янв.', 'февр.', 'март', 'апр.', 'май', 'июнь', 'июль', 'авг.', 'сент.', 'окт.', 'нояб.', 'дек.'],
            monthsNarrow: ['Я', 'Ф', 'М', 'А', 'М', 'И', 'И', 'А', 'С', 'О', 'Н', 'Д'],
            am: 'AM', pm: 'PM', defaultHour12: false, order: 'dmy', sep: '.'
        }
    };

    function pad2(n) { return n < 10 ? '0' + n : String(n); }

    function resolveLocale(locales) {
        let tag = '';
        if (Array.isArray(locales) && locales.length > 0) {
            tag = String(locales[0] || '');
        } else if (typeof locales === 'string') {
            tag = locales;
        }
        const raw = tag.trim().toLowerCase().replace(/_/g, '-');
        const lang = raw.split('-')[0];
        if (lang && LOCALES[lang]) {
            const base = LOCALES[lang];
            if (lang === 'en' && (raw === 'en-gb' || raw === 'en-au' || raw === 'en-nz')) {
                return Object.assign({}, base, { order: 'dmy', defaultHour12: false });
            }
            return base;
        }
        return LOCALES.en;
    }

    function expandStyles(opts, mode) {
        const o = opts && typeof opts === 'object' ? Object.assign({}, opts) : {};
        if (o.dateStyle) {
            if (o.dateStyle === 'full') {
                o.weekday = 'long'; o.year = 'numeric'; o.month = 'long'; o.day = 'numeric';
            } else if (o.dateStyle === 'long') {
                o.year = 'numeric'; o.month = 'long'; o.day = 'numeric';
            } else if (o.dateStyle === 'medium') {
                o.year = 'numeric'; o.month = 'short'; o.day = 'numeric';
            } else {
                o.year = 'numeric'; o.month = 'numeric'; o.day = 'numeric';
            }
        }
        if (o.timeStyle) {
            o.hour = '2-digit'; o.minute = '2-digit';
            if (o.timeStyle !== 'short') o.second = '2-digit';
        }
        const hasAnyDate = !!(o.weekday || o.year || o.month || o.day);
        const hasAnyTime = !!(o.hour || o.minute || o.second);
        if (!hasAnyDate && !hasAnyTime) {
            if (mode === 'date') {
                o.year = 'numeric'; o.month = 'numeric'; o.day = 'numeric';
            } else if (mode === 'time') {
                o.hour = '2-digit'; o.minute = '2-digit'; o.second = '2-digit';
            } else {
                o.year = 'numeric'; o.month = 'numeric'; o.day = 'numeric';
                o.hour = '2-digit'; o.minute = '2-digit'; o.second = '2-digit';
            }
        }
        return o;
    }

    function formatDateParts(dateObj, locales, options, mode) {
        const d = dateObj instanceof Date ? dateObj : new Date(dateObj === undefined ? Date.now() : dateObj);
        if (Number.isNaN(d.getTime())) return [{ type: 'literal', value: 'Invalid Date' }];
        const loc = resolveLocale(locales);
        const o = expandStyles(options, mode);
        const parts = [];

        const yearVal = d.getFullYear();
        const monthIdx = d.getMonth();
        const dayVal = d.getDate();
        const wdIdx = d.getDay();

        const hasDate = !!(o.weekday || o.year || o.month || o.day);
        const hasTime = !!(o.hour || o.minute || o.second);

        if (hasDate) {
            const wdStr = o.weekday === 'long' ? loc.weekdaysLong[wdIdx]
                : o.weekday === 'short' ? loc.weekdaysShort[wdIdx]
                : o.weekday === 'narrow' ? loc.weekdaysNarrow[wdIdx]
                : null;
            const yStr = o.year === '2-digit' ? pad2(yearVal % 100)
                : o.year ? String(yearVal) : null;
            const mStr = o.month === 'long' ? loc.monthsLong[monthIdx]
                : o.month === 'short' ? loc.monthsShort[monthIdx]
                : o.month === 'narrow' ? loc.monthsNarrow[monthIdx]
                : o.month === '2-digit' ? pad2(monthIdx + 1)
                : o.month === 'numeric' ? String(monthIdx + 1)
                : null;
            const dStr = o.day === '2-digit' ? pad2(dayVal)
                : o.day === 'numeric' ? String(dayVal)
                : null;
            const monthIsWord = o.month === 'long' || o.month === 'short' || o.month === 'narrow';

            if (wdStr && !loc.cjkYmd) {
                parts.push({ type: 'weekday', value: wdStr });
                if (yStr || mStr || dStr) parts.push({ type: 'literal', value: ', ' });
            }

            if (loc.cjkYmd && (yStr || mStr || dStr)) {
                if (monthIsWord) {
                    if (yStr) { parts.push({ type: 'year', value: yStr }); parts.push({ type: 'literal', value: '年' }); }
                    if (mStr) { parts.push({ type: 'month', value: mStr }); }
                    if (dStr) { parts.push({ type: 'day', value: dStr }); parts.push({ type: 'literal', value: '日' }); }
                } else {
                    const seq = [
                        yStr ? { type: 'year', value: yStr } : null,
                        mStr ? { type: 'month', value: mStr } : null,
                        dStr ? { type: 'day', value: dStr } : null
                    ].filter(Boolean);
                    seq.forEach((p, i) => {
                        if (i > 0) parts.push({ type: 'literal', value: loc.sep });
                        parts.push(p);
                    });
                }
                if (wdStr) {
                    parts.push({ type: 'literal', value: ' ' });
                    parts.push({ type: 'weekday', value: wdStr });
                }
            } else if (yStr || mStr || dStr) {
                if (monthIsWord) {
                    if (loc.order === 'dmy') {
                        if (dStr) { parts.push({ type: 'day', value: dStr }); if (mStr || yStr) parts.push({ type: 'literal', value: ' ' }); }
                        if (mStr) { parts.push({ type: 'month', value: mStr }); if (yStr) parts.push({ type: 'literal', value: ' ' }); }
                        if (yStr) parts.push({ type: 'year', value: yStr });
                    } else {
                        if (mStr) { parts.push({ type: 'month', value: mStr }); if (dStr) parts.push({ type: 'literal', value: ' ' }); }
                        if (dStr) { parts.push({ type: 'day', value: dStr }); if (yStr) parts.push({ type: 'literal', value: ', ' }); }
                        else if (mStr && yStr) parts.push({ type: 'literal', value: ' ' });
                        if (yStr) parts.push({ type: 'year', value: yStr });
                    }
                } else {
                    const orderMap = { y: yStr ? { type: 'year', value: yStr } : null, m: mStr ? { type: 'month', value: mStr } : null, d: dStr ? { type: 'day', value: dStr } : null };
                    const seq = loc.order.split('').map(k => orderMap[k]).filter(Boolean);
                    seq.forEach((p, i) => {
                        if (i > 0) parts.push({ type: 'literal', value: loc.sep });
                        parts.push(p);
                    });
                }
            } else if (wdStr && loc.cjkYmd) {
                parts.push({ type: 'weekday', value: wdStr });
            }
        }

        if (hasDate && hasTime) {
            parts.push({ type: 'literal', value: ', ' });
        }

        if (hasTime) {
            const h24 = d.getHours();
            const min = d.getMinutes();
            const sec = d.getSeconds();
            const use12 = o.hourCycle
                ? (o.hourCycle === 'h11' || o.hourCycle === 'h12')
                : (typeof o.hour12 === 'boolean' ? o.hour12 : loc.defaultHour12);
            const isPm = h24 >= 12;
            const hDisp = use12 ? ((h24 % 12) || 12) : h24;
            const timeSeq = [];
            if (o.hour) {
                timeSeq.push({ type: 'hour', value: o.hour === '2-digit' ? pad2(hDisp) : String(hDisp) });
            }
            if (o.minute) {
                timeSeq.push({ type: 'minute', value: o.minute === '2-digit' || o.hour ? pad2(min) : String(min) });
            }
            if (o.second) {
                timeSeq.push({ type: 'second', value: o.second === '2-digit' || o.minute ? pad2(sec) : String(sec) });
            }
            timeSeq.forEach((p, i) => {
                if (i > 0) parts.push({ type: 'literal', value: ':' });
                parts.push(p);
            });
            if (use12 && o.hour) {
                parts.push({ type: 'literal', value: ' ' });
                parts.push({ type: 'dayPeriod', value: isPm ? loc.pm : loc.am });
            }
        }

        return parts;
    }

    function formatDate(dateObj, locales, options, mode) {
        return formatDateParts(dateObj, locales, options, mode).map(p => p.value).join('');
    }

    Date.prototype.toLocaleDateString = function (locales, options) {
        return formatDate(this, locales, options, 'date');
    };
    Date.prototype.toLocaleTimeString = function (locales, options) {
        return formatDate(this, locales, options, 'time');
    };
    Date.prototype.toLocaleString = function (locales, options) {
        return formatDate(this, locales, options, 'datetime');
    };

    if (typeof globalThis.Intl !== 'object' || globalThis.Intl === null) {
        globalThis.Intl = {};
    }
    if (typeof globalThis.Intl.DateTimeFormat !== 'function') {
        globalThis.Intl.DateTimeFormat = function DateTimeFormat(locales, options) {
            const loc = locales;
            const opts = options;
            return {
                format(date) { return formatDate(date, loc, opts, 'date'); },
                formatToParts(date) { return formatDateParts(date, loc, opts, 'date'); },
                resolvedOptions() { return Object.assign({ locale: typeof loc === 'string' && loc ? loc : 'en-US' }, opts || {}); }
            };
        };
    }
})();

class Vec2 {
    constructor(x, y) {
        if (typeof x === 'string') {
            const p = x.trim().split(/\s+/);
            this.x = Number(p[0]) || 0;
            this.y = p.length > 1 ? (Number(p[1]) || 0) : this.x;
        } else if (x && typeof x === 'object') {
            this.x = Number(x.x) || 0;
            this.y = Number(x.y) || 0;
        } else if (x === undefined) {
            this.x = 0;
            this.y = 0;
        } else if (y === undefined) {
            this.x = Number(x) || 0;
            this.y = this.x;
        } else {
            this.x = Number(x) || 0;
            this.y = Number(y) || 0;
        }
    }
    copy() { return new Vec2(this.x, this.y); }
    add(v) {
        if (typeof v === 'number') return new Vec2(this.x + v, this.y + v);
        return new Vec2(this.x + (v.x || 0), this.y + (v.y || 0));
    }
    subtract(v) {
        if (typeof v === 'number') return new Vec2(this.x - v, this.y - v);
        return new Vec2(this.x - (v.x || 0), this.y - (v.y || 0));
    }
    multiply(v) {
        if (typeof v === 'number') return new Vec2(this.x * v, this.y * v);
        return new Vec2(this.x * (v.x || 0), this.y * (v.y || 0));
    }
    divide(v) {
        if (typeof v === 'number') return new Vec2(this.x / v, this.y / v);
        return new Vec2(this.x / (v.x || 1), this.y / (v.y || 1));
    }
    length() { return Math.hypot(this.x, this.y); }
    lengthSqr() { return this.x * this.x + this.y * this.y; }
    normalize() {
        const l = this.length();
        return l > 1e-8 ? new Vec2(this.x / l, this.y / l) : new Vec2(0, 0);
    }
    dot(v) { return this.x * v.x + this.y * v.y; }
    min(v) {
        if (typeof v === 'number') return new Vec2(Math.min(this.x, v), Math.min(this.y, v));
        return new Vec2(Math.min(this.x, v.x), Math.min(this.y, v.y));
    }
    max(v) {
        if (typeof v === 'number') return new Vec2(Math.max(this.x, v), Math.max(this.y, v));
        return new Vec2(Math.max(this.x, v.x), Math.max(this.y, v.y));
    }
    abs() { return new Vec2(Math.abs(this.x), Math.abs(this.y)); }
    round() { return new Vec2(Math.round(this.x), Math.round(this.y)); }
    floor() { return new Vec2(Math.floor(this.x), Math.floor(this.y)); }
    ceil() { return new Vec2(Math.ceil(this.x), Math.ceil(this.y)); }
    mix(v, t) { return new Vec2(this.x + (v.x - this.x) * t, this.y + (v.y - this.y) * t); }
    equals(v) { return !!v && this.x === v.x && this.y === v.y; }
    toString() { return this.x + ' ' + this.y; }
}

class Vec3 {
    constructor(x, y, z) {
        if (typeof x === 'string') {
            const p = x.trim().split(/\s+/);
            this.x = Number(p[0]) || 0;
            this.y = p.length > 1 ? (Number(p[1]) || 0) : this.x;
            this.z = p.length > 2 ? (Number(p[2]) || 0) : this.y;
        } else if (x && typeof x === 'object') {
            this.x = Number(x.x) || 0;
            this.y = Number(x.y) || 0;
            this.z = Number(x.z) || 0;
        } else if (x === undefined) {
            this.x = 0;
            this.y = 0;
            this.z = 0;
        } else if (y === undefined) {
            this.x = Number(x) || 0;
            this.y = this.x;
            this.z = this.x;
        } else {
            this.x = Number(x) || 0;
            this.y = Number(y) || 0;
            this.z = z === undefined ? 0 : (Number(z) || 0);
        }
    }
    get r() { return this.x; }
    set r(v) { this.x = Number(v) || 0; }
    get g() { return this.y; }
    set g(v) { this.y = Number(v) || 0; }
    get b() { return this.z; }
    set b(v) { this.z = Number(v) || 0; }
    copy() { return new Vec3(this.x, this.y, this.z); }
    add(v) {
        if (typeof v === 'number') return new Vec3(this.x + v, this.y + v, this.z + v);
        return new Vec3(this.x + (v.x || 0), this.y + (v.y || 0), this.z + (v.z || 0));
    }
    subtract(v) {
        if (typeof v === 'number') return new Vec3(this.x - v, this.y - v, this.z - v);
        return new Vec3(this.x - (v.x || 0), this.y - (v.y || 0), this.z - (v.z || 0));
    }
    multiply(v) {
        if (typeof v === 'number') return new Vec3(this.x * v, this.y * v, this.z * v);
        return new Vec3(this.x * (v.x || 0), this.y * (v.y || 0), this.z * (v.z || 0));
    }
    divide(v) {
        if (typeof v === 'number') return new Vec3(this.x / v, this.y / v, this.z / v);
        return new Vec3(this.x / (v.x || 1), this.y / (v.y || 1), this.z / (v.z || 1));
    }
    length() { return Math.hypot(this.x, this.y, this.z); }
    lengthSqr() { return this.x * this.x + this.y * this.y + this.z * this.z; }
    normalize() {
        const l = this.length();
        return l > 1e-8 ? new Vec3(this.x / l, this.y / l, this.z / l) : new Vec3(0, 0, 0);
    }
    dot(v) { return this.x * v.x + this.y * v.y + this.z * v.z; }
    cross(v) {
        return new Vec3(
            this.y * v.z - this.z * v.y,
            this.z * v.x - this.x * v.z,
            this.x * v.y - this.y * v.x
        );
    }
    min(v) {
        if (typeof v === 'number') return new Vec3(Math.min(this.x, v), Math.min(this.y, v), Math.min(this.z, v));
        return new Vec3(Math.min(this.x, v.x), Math.min(this.y, v.y), Math.min(this.z, v.z));
    }
    max(v) {
        if (typeof v === 'number') return new Vec3(Math.max(this.x, v), Math.max(this.y, v), Math.max(this.z, v));
        return new Vec3(Math.max(this.x, v.x), Math.max(this.y, v.y), Math.max(this.z, v.z));
    }
    abs() { return new Vec3(Math.abs(this.x), Math.abs(this.y), Math.abs(this.z)); }
    round() { return new Vec3(Math.round(this.x), Math.round(this.y), Math.round(this.z)); }
    floor() { return new Vec3(Math.floor(this.x), Math.floor(this.y), Math.floor(this.z)); }
    ceil() { return new Vec3(Math.ceil(this.x), Math.ceil(this.y), Math.ceil(this.z)); }
    mix(v, t) {
        return new Vec3(
            this.x + (v.x - this.x) * t,
            this.y + (v.y - this.y) * t,
            this.z + (v.z - this.z) * t
        );
    }
    equals(v) { return !!v && this.x === v.x && this.y === v.y && this.z === v.z; }
    toString() { return this.x + ' ' + this.y + ' ' + this.z; }
}

// Position, rotation and scale of a layer, as 16 numbers in column-major order.
class Mat4 {
    constructor(m) {
        this.m = m ? Array.from(m.m || m) : [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
    }
    // Rotates around X, then Y, then Z.
    static compose(position, angles, scale) {
        const [a, b, c] = [angles.x, angles.y, angles.z].map(v => v * Math.PI / 180);
        const [sa, ca, sb, cb] = [Math.sin(a), Math.cos(a), Math.sin(b), Math.cos(b)];
        const [sc, cc] = [Math.sin(c), Math.cos(c)];
        const [x, y, z] = [scale.x, scale.y, scale.z];
        return new Mat4([
            cb * cc * x, cb * sc * x, -sb * x, 0,
            (sa * sb * cc - ca * sc) * y, (sa * sb * sc + ca * cc) * y, sa * cb * y, 0,
            (ca * sb * cc + sa * sc) * z, (ca * sb * sc - sa * cc) * z, ca * cb * z, 0,
            position.x, position.y, position.z, 1,
        ]);
    }
    multiply(other) {
        const out = new Mat4();
        for (let i = 0; i < 16; i++) {
            const column = i - i % 4;
            out.m[i] = [0, 1, 2, 3].reduce((sum, k) => sum + this.m[i % 4 + k * 4] * other.m[column + k], 0);
        }
        return out;
    }
    // Only this one changes the matrix, if it is given a position.
    translation(position) {
        if (position === undefined) return new Vec3(this.m[12], this.m[13], this.m[14]);
        this.m.splice(12, 3, position.x, position.y, position.z || 0);
        return this;
    }
    // The angles in radians that `compose()` would need.
    __angles() {
        const m = this.m;
        const [x, y, z] = [0, 4, 8].map(i => Math.hypot(m[i], m[i + 1], m[i + 2]) || 1);
        const tilt = Math.asin(Math.min(Math.max(-m[2] / x, -1), 1));
        return new Vec3(Math.atan2(m[6] / y, m[10] / z), tilt, Math.atan2(m[1], m[0]));
    }
}

globalThis.Vec2 = Vec2;
globalThis.Vec3 = Vec3;
globalThis.Mat4 = Mat4;
globalThis.__weMakeVec2 = (x, y) => new Vec2(x, y);
globalThis.__weMakeVec3 = (x, y, z) => new Vec3(x, y, z);

globalThis.__WE_MODULES = {
    WEMath: {
        deg2rad: Math.PI / 180.0,
        rad2deg: 180.0 / Math.PI,
        mix(a, b, t) { return a + (b - a) * t; },
        clamp(v, lo, hi) { return Math.min(Math.max(v, lo), hi); },
        smoothStep(edge0, edge1, x) {
            const d = edge1 - edge0;
            const t = d !== 0 ? Math.min(Math.max((x - edge0) / d, 0.0), 1.0) : 0.0;
            return t * t * (3.0 - 2.0 * t);
        },
        sign(x) { return x > 0 ? 1 : (x < 0 ? -1 : 0); },
        fract(x) { return x - Math.floor(x); },
        mod(x, y) { return y !== 0 ? ((x % y) + y) % y : 0; },
        step(edge, x) { return x < edge ? 0.0 : 1.0; },
    },
    WEColor: {
        normalizeColor(v) {
            if (typeof v === 'string') return new Vec3(v);
            if (v instanceof Vec3) return v.copy();
            return new Vec3(1, 1, 1);
        },
        rgb2hsv(c) {
            const r = c.x, g = c.y, b = c.z;
            const max = Math.max(r, g, b), min = Math.min(r, g, b);
            const d = max - min;
            let h = 0;
            const s = max === 0 ? 0 : d / max;
            const v = max;
            if (d !== 0) {
                if (max === r) h = ((g - b) / d + (g < b ? 6 : 0)) / 6;
                else if (max === g) h = ((b - r) / d + 2) / 6;
                else h = ((r - g) / d + 4) / 6;
            }
            return new Vec3(h, s, v);
        },
        hsv2rgb(c) {
            const h = c.x, s = c.y, v = c.z;
            const i = Math.floor(h * 6);
            const f = h * 6 - i;
            const p = v * (1 - s);
            const q = v * (1 - f * s);
            const t = v * (1 - (1 - f) * s);
            switch (i % 6) {
                case 0: return new Vec3(v, t, p);
                case 1: return new Vec3(q, v, p);
                case 2: return new Vec3(p, v, t);
                case 3: return new Vec3(p, q, v);
                case 4: return new Vec3(t, p, v);
                default: return new Vec3(v, p, q);
            }
        },
    },
    WEVector: {
        angleVector2(deg) {
            const r = deg * (Math.PI / 180.0);
            return new Vec2(Math.cos(r), Math.sin(r));
        },
        vectorAngle2(v) {
            return Math.atan2(v.y, v.x) * (180.0 / Math.PI);
        },
        angleVector3(angles) {
            const pitch = ((angles && angles.x) || 0) * (Math.PI / 180.0);
            const yaw = ((angles && angles.y) || 0) * (Math.PI / 180.0);
            const cp = Math.cos(pitch);
            return new Vec3(cp * Math.cos(yaw), Math.sin(pitch), cp * Math.sin(yaw));
        },
        vectorAngle3(v) {
            const vx = (v && v.x) || 0;
            const vy = (v && v.y) || 0;
            const vz = (v && v.z) || 0;
            const horiz = Math.hypot(vx, vz);
            const pitch = Math.atan2(vy, horiz) * (180.0 / Math.PI);
            const yaw = Math.atan2(vz, vx) * (180.0 / Math.PI);
            return new Vec3(pitch, yaw, 0);
        },
    },
};

globalThis.shared = {};

globalThis.__createScriptPropertiesWithOverrides = function(overrides) {
    const props = {};
    const addField = function(cfg) {
        if (cfg && typeof cfg.name === 'string') {
            let val = cfg.value;
            if (overrides && Object.prototype.hasOwnProperty.call(overrides, cfg.name)) {
                val = overrides[cfg.name];
            }
            props[cfg.name] = val;
        }
        return builder;
    };
    const addColorField = function(cfg) {
        if (cfg && typeof cfg.name === 'string') {
            let val = cfg.value;
            if (overrides && Object.prototype.hasOwnProperty.call(overrides, cfg.name)) {
                val = overrides[cfg.name];
            }
            props[cfg.name] = typeof val === 'string' ? new Vec3(val) : val;
        }
        return builder;
    };
    const builder = {
        addSlider: addField,
        addCheckbox: addField,
        addText: addField,
        addCombo: addField,
        addColor: addColorField,
        addFile: addField,
        addDirectory: addField,
        addTextBox: addField,
        finish() { return props; },
    };
    return builder;
};

globalThis.createScriptProperties = function() {
    return globalThis.__createScriptPropertiesWithOverrides(null);
};

globalThis.__weTimers = [];
globalThis.__weNextTimerId = 1;
globalThis.__weAudioBuffers = [];
globalThis.__weScripts = [];
globalThis.__weLayers = {};
globalThis.__weLayerList = [];
globalThis.__weLayerOrder = [];
globalThis.__weMutatedLayers = Object.create(null);
globalThis.__weLayerOps = [];
globalThis.__weSoundOps = [];

// The static camera: the view of the scene while no camera layer is active.
globalThis.__weCamera = { eye: [0, 0, 1], center: [0, 0, 0], up: [0, 1, 0], zoom: 1 };
globalThis.__weInitialCamera = null;
globalThis.__weCameraChanged = false;

globalThis.__weSetCamera = function(json) {
    globalThis.__weCamera = JSON.parse(json);
    if (!globalThis.__weInitialCamera) globalThis.__weInitialCamera = JSON.parse(json);
};

globalThis.__weCameraTransforms = function(camera) {
    const point = ([x, y, z]) => new Vec3(x, y, z);
    return {
        eye: point(camera.eye),
        center: point(camera.center),
        up: point(camera.up),
        zoom: camera.zoom,
    };
};
globalThis.__weNextDynId = 1;
globalThis.__weTimelines = [];
globalThis.__weEffects = [];

globalThis.localStorage = (function() {
    const store = Object.create(null);
    return {
        LOCATION_GLOBAL: 0,
        LOCATION_SCREEN: 1,
        get(key) { return Object.prototype.hasOwnProperty.call(store, key) ? store[key] : undefined; },
        set(key, val) { store[key] = val; },
        delete(key) { delete store[key]; },
        clear() { for (const k in store) delete store[k]; },
    };
})();

globalThis.MediaPlaybackEvent = {
    PLAYBACK_STOPPED: 0,
    PLAYBACK_PLAYING: 1,
    PLAYBACK_PAUSED: 2,
};

globalThis.__weScene = {
    ambientColor: new Vec3(1, 1, 1),
    skylightColor: new Vec3(1, 1, 1),
    clearColor: new Vec3(0, 0, 0),
    bloomStrength: 2.0,
    bloomThreshold: 0.65,
    fov: 50.0,
    camerashake: false,
    getLayer(name) {
        if (typeof name === 'number') {
            return globalThis.__weLayerList[name] || null;
        }
        if (typeof name !== 'string') return null;
        return globalThis.__weLayers[name] || null;
    },
    getInitialLayer(name) {
        return this.getLayer(name);
    },
    getAnimation(name) {
        if (name == null || name === '') return null;
        const list = globalThis.__weTimelines;
        const found = list.find(t => t.animation.name === name) || list.find(t => t.property === name);
        return found ? list[found.leader].animation : null;
    },
    getInitialLayerConfig(layer) {
        const found = typeof layer === 'object' ? layer : this.getLayer(layer);
        return found ? found.__config : null;
    },
    duplicateLayer() { return null; },
    getActiveCamera() { return null; },
    setActiveCamera() { return false; },
    createModelData() { return { applyData() {}, replaceData() {} }; },
    destroyModelData() {},
    getLayerCount() {
        return globalThis.__weLayerList.length;
    },
    getLayerIndex(layer) {
        // A layer object is looked up by its key: several layers can share a name.
        const name = typeof layer === 'string' ? layer : (layer && (layer.__key || layer.name));
        const index = globalThis.__weLayerOrder.indexOf(name);
        if (index >= 0) return index;
        for (let i = 0; i < globalThis.__weLayerList.length; i++) {
            if (globalThis.__weLayerList[i].name === name) return i;
        }
        return 0;
    },
    enumerateLayers() {
        return globalThis.__weLayerList.slice();
    },
    getCameraTransforms() {
        return globalThis.__weCameraTransforms(globalThis.__weCamera);
    },
    getInitialCameraTransforms() {
        return globalThis.__weCameraTransforms(
            globalThis.__weInitialCamera || globalThis.__weCamera);
    },
    setCameraTransforms(transforms) {
        if (transforms === null || typeof transforms !== 'object') return false;
        const camera = globalThis.__weCamera;
        for (const member of ['eye', 'center', 'up']) {
            const point = transforms[member];
            if (point && [point.x, point.y, point.z].every(Number.isFinite)) {
                camera[member] = [point.x, point.y, point.z];
            }
        }
        if (Number.isFinite(transforms.zoom)) camera.zoom = transforms.zoom;
        globalThis.__weCameraChanged = true;
        return true;
    },
    createLayer(asset) {
        const name = '__dyn_' + (globalThis.__weNextDynId++);
        const layer = globalThis.__weRegisterLayer({
            name: name,
            origin: [0, 0, 0],
            scale: [1, 1, 1],
            angles: [0, 0, 0],
            alpha: 1,
            visible: true,
            color: [1, 1, 1],
            text: '',
        });
        globalThis.__weLayerOps.push({ op: 'create', name: name, asset: String(asset || '') });
        return layer;
    },
    destroyLayer(layer) {
        if (!layer || typeof layer.__key !== 'string') return;
        const name = layer.__key;
        globalThis.__weLayerOps.push({ op: 'destroy', name: name });
        delete globalThis.__weLayers[name];
        delete globalThis.__weMutatedLayers[name];
        const idx = globalThis.__weLayerList.indexOf(layer);
        if (idx >= 0) globalThis.__weLayerList.splice(idx, 1);
    },
    sortLayer(layer, index) {
        if (!layer || typeof layer.__key !== 'string') return;
        const idx = Math.max(0, Math.floor(Number(index) || 0));
        globalThis.__weLayerOps.push({ op: 'sort', name: layer.__key, index: idx });
    },
};

// Settings of the scene that scripts can change, with the names they have in a scene.
globalThis.__weSettings = {};
globalThis.__weSettingsChanged = false;

globalThis.__weSetSettings = function(json) {
    Object.assign(globalThis.__weSettings, JSON.parse(json));
    for (const name of Object.keys(globalThis.__weSettings)) {
        Object.defineProperty(globalThis.__weScene, name, {
            configurable: true,
            enumerable: true,
            get() { return globalThis.__weSettings[name]; },
            set(value) {
                const isSwitch = typeof globalThis.__weSettings[name] === 'boolean';
                globalThis.__weSettings[name] = isSwitch ? Boolean(value) : Number(value) || 0;
                globalThis.__weSettingsChanged = true;
            },
        });
    }
};

// Documented parts of the API that Frame does not draw yet. They return neutral values, so that a
// script that uses one of them still does everything else.
globalThis.__weAnimationLayerDefaults = {
    addEndedCallback() {},
    requestTarget() { return false; },
    getTarget() { return ''; },
    getState() { return ''; },
    getAvailableTargetRequests() { return []; },
    setBlendParameter() { return false; },
    getBlendParameter() { return 0; },
    resetBlendParameter() { return false; },
    resetBlendParameters() { return false; },
};

// Layers whose bones some script has read. The scene tells where they are in every frame.
globalThis.__weReadPuppets = [];
globalThis.__weReadPuppetsChanged = false;

globalThis.__weLayerDefaults = {
    __bones: [],
    __place: new Mat4(),
    __readBone(nameOrIdx) {
        if (!this.__isRead) {
            this.__isRead = true;
            globalThis.__weReadPuppets.push(this.__key);
            globalThis.__weReadPuppetsChanged = true;
        }
        return globalThis.__wePick(this.__bones, nameOrIdx);
    },
    rotateObjectSpace(angles) { this.angles = this.__angles.add(new Vec3(angles)); },
    setParent(parent) {
        const layer = globalThis.__weScene.getLayer(parent);
        this.__parent = layer ? layer.__key : '';
    },
    getAttachmentIndex() { return -1; },
    getAttachmentMatrix() { return this.getTransformMatrix(); },
    getAttachmentOrigin() { return this.getTransformMatrix().translation(); },
    getAttachmentAngles() { return this.angles; },
    getBoneCount() { return this.__bones.length; },
    getBoneIndex(name) { return this.__bones.findIndex((bone) => bone.name === name); },
    getBoneParentIndex(child) { return (globalThis.__wePick(this.__bones, child) || { parent: -1 }).parent; },
    getBoneTransform(nameOrIdx) {
        let bone = this.__readBone(nameOrIdx);
        if (!bone) return new Mat4();
        let transform = bone.transform;
        while ((bone = this.__bones[bone.parent])) transform = bone.transform.multiply(transform);
        return this.__place.multiply(transform);
    },
    setBoneTransform() {},
    getLocalBoneTransform(nameOrIdx) {
        const bone = this.__readBone(nameOrIdx);
        return new Mat4(bone && bone.transform);
    },
    setLocalBoneTransform() {},
    getLocalBoneAngles(nameOrIdx) { return this.getLocalBoneTransform(nameOrIdx).__angles(); },
    setLocalBoneAngles() {},
    getLocalBoneOrigin(nameOrIdx) { return this.getLocalBoneTransform(nameOrIdx).translation(); },
    setLocalBoneOrigin() {},
    applyBonePhysicsImpulse() {},
    resetBonePhysicsSimulation() {},
    getBlendShapeIndex() { return -1; },
    getBlendShapeWeight() { return 0; },
    setBlendShapeWeight() {},
    emitParticles() {},
};

// The member of a list with a name or an index, or `null`.
globalThis.__wePick = function(list, nameOrIdx) {
    const found = typeof nameOrIdx === 'number'
        ? list[nameOrIdx]
        : list.find((item) => item.name === nameOrIdx);
    return found || null;
};

// An effect of a layer. Scripts can turn it on and off, but not change its materials yet.
globalThis.__weEffect = function({ name, visible }, changed) {
    return {
        name,
        get visible() { return visible; },
        set visible(v) {
            if (Boolean(v) === visible) return;
            visible = Boolean(v);
            changed();
        },
        getMaterial() { return {}; },
        getMaterialCount() { return 1; },
        setMaterialProperty() {},
        executeMaterialFunction() {},
    };
};

globalThis.__weRegisterLayer = function(d) {
    const existing = globalThis.__weLayers[d.name];
    if (existing) {
        return existing;
    }
    const name = d.name;
    const markDirty = (property) => {
        const changes = globalThis.__weMutatedLayers;
        (changes[name] || (changes[name] = Object.create(null)))[property] = true;
    };
    const layer = {
        // Layers that share a name have a number after it, which scripts do not see.
        name: name.split('\u0001')[0],
        __key: name,
        __config: d,
        __parent: d.parent || '',
        __markDirty: markDirty,
        __origin: new Vec3(d.origin[0], d.origin[1], d.origin[2]),
        __scale: new Vec3(d.scale[0], d.scale[1], d.scale[2]),
        __angles: new Vec3(d.angles[0], d.angles[1], d.angles[2]),
        __alpha: d.alpha,
        __visible: d.visible,
        __color: new Vec3(d.color[0], d.color[1], d.color[2]),
        __text: d.text,
        __alignment: d.alignment || 'center',
        __solid: d.solid !== false,
        // `null` if what the layer has is not known.
        __effectList: d.effects
            ? d.effects.map((effect) => globalThis.__weEffect(effect, () => markDirty('effects')))
            : null,
        __clips: [],
        __animationList: null,
        get __effects() { return this.__effectList.map((effect) => effect.visible); },
        get __animations() { return this.__animationList.map((animation) => animation.__state()); },
        __texFrame: null,
        __texFrameCount: 1,
        __texDuration: 1.0,
        __texPlaying: true,
        __texControlled: false,
        __texElapsed: 0.0,
        get origin() { return this.__origin.copy(); },
        set origin(v) { this.__origin = new Vec3(v); markDirty('origin'); },
        get scale() { return this.__scale.copy(); },
        set scale(v) { this.__scale = new Vec3(v); markDirty('scale'); },
        get angles() { return this.__angles.copy(); },
        set angles(v) { this.__angles = new Vec3(v); markDirty('angles'); },
        get alpha() { return this.__alpha; },
        set alpha(v) { this.__alpha = Number(v) || 0; markDirty('alpha'); },
        get visible() { return this.__visible; },
        set visible(v) { this.__visible = Boolean(v); markDirty('visible'); },
        get color() { return this.__color.copy(); },
        set color(v) { this.__color = new Vec3(v); markDirty('color'); },
        get text() { return this.__text; },
        set text(v) { this.__text = String(v == null ? '' : v); markDirty('text'); },
        get alignment() { return this.__alignment; },
        set alignment(v) { this.__alignment = String(v || 'center'); markDirty('alignment'); },
        __soundPlaying: false,
        __volume: 1.0,
        play() {
            globalThis.__weSoundOps.push({ op: 'play', name: name });
            this.__soundPlaying = true;
        },
        stop() {
            globalThis.__weSoundOps.push({ op: 'stop', name: name });
            this.__soundPlaying = false;
        },
        pause() {
            globalThis.__weSoundOps.push({ op: 'pause', name: name });
            this.__soundPlaying = false;
        },
        isPlaying() { return this.__soundPlaying; },
        get volume() { return this.__volume; },
        set volume(v) {
            const next = Math.min(1, Math.max(0, Number(v) || 0));
            if (next === this.__volume) return;
            this.__volume = next;
            globalThis.__weSoundOps.push({ op: 'volume', name: name, value: next });
        },
        getMaterial() { return {}; },
        getEffect(nameOrIdx) {
            if (this.__effectList) return globalThis.__wePick(this.__effectList, nameOrIdx);
            const name = String(nameOrIdx == null ? '' : nameOrIdx);
            return globalThis.__weEffect({ name, visible: true }, () => {});
        },
        getEffectCount() { return (this.__effectList || []).length; },
        getAnimation(animName) {
            return globalThis.__weFindTimeline(name, animName) || {
                ...globalThis.__weAnimationLayerDefaults,
                name: String(animName == null ? '' : animName),
                rate: 1.0,
                blend: 1.0,
                play() {},
                pause() {},
                stop() {},
                isPlaying() { return true; },
                getFrame() { return 0; },
                setFrame() {},
            };
        },
        getAnimationLayer(nameOrIdx) {
            if (this.__animationList) return globalThis.__wePick(this.__animationList, nameOrIdx);
            return this.getAnimation(nameOrIdx);
        },
        getAnimationLayerCount() { return (this.__animationList || []).length; },
        createAnimationLayer(animation, config) {
            const list = this.__animationList;
            if (!list) return this.getAnimation('');
            const described = animation !== null && typeof animation === 'object';
            const options = { ...(described ? animation : { animation }), ...config };
            const clip = this.__clips.find((c) => c.name === options.animation || c.id === options.animation);
            if (!clip) return null;
            const added = globalThis.__weAnimationLayer(this, clip, options);
            const firstAdditive = list.findIndex((other) => other.additive);
            const index = options.autosort && !added.additive ? firstAdditive : -1;
            list.splice(index < 0 ? list.length : index, 0, added);
            markDirty('animations');
            return added;
        },
        playSingleAnimation(animation, config) {
            return this.createAnimationLayer(animation, { ...config, once: true });
        },
        destroyAnimationLayer(layerNameOrIdx) {
            const list = this.__animationList || [];
            const found = list.includes(layerNameOrIdx)
                ? layerNameOrIdx
                : globalThis.__wePick(list, layerNameOrIdx);
            if (!found) return false;
            list.splice(list.indexOf(found), 1);
            globalThis.__weWatchedAnimations.delete(found);
            markDirty('animations');
            return true;
        },
        getParticle(pName) {
            return {
                name: String(pName == null ? '' : pName),
                start() {},
                stop() {},
                pause() {},
                isPlaying() { return true; },
                getControlPoint() { return { offset: new Vec3(0, 0, 0) }; },
            };
        },
        getVideoTexture() {
            return {
                play() {},
                pause() {},
                stop() {},
                isPlaying() { return true; },
                getCurrentTime() { return 0; },
                setCurrentTime() {},
                getDuration() { return 0; },
            };
        },
        getParent() { return globalThis.__weLayers[this.__parent] || null; },
        getChildren() { return globalThis.__weLayerList.filter(l => l.__parent === name); },
        getTransformMatrix() {
            const local = Mat4.compose(this.__origin, this.__angles, this.__scale);
            const parent = this.getParent();
            return parent ? parent.getTransformMatrix().multiply(local) : local;
        },
        size: new Vec2(100, 100),
        parallaxDepth: new Vec2(0, 0),
        get solid() { return this.__solid; },
        set solid(v) { this.__solid = Boolean(v); markDirty('solid'); },
        id: 0,
        getTextureAnimation() {
            const self = this;
            return {
                setFrame(idx) {
                    const raw = Math.max(0, Math.floor(Number(idx) || 0));
                    const fc = self.__texFrameCount | 0;
                    const n = fc > 1 ? Math.min(fc - 1, raw) : raw;
                    self.__texControlled = true;
                    if (self.__texDuration > 0 && fc > 1) {
                        self.__texElapsed = (n / fc) * self.__texDuration;
                    }
                    if (self.__texFrame !== n) {
                        self.__texFrame = n;
                        markDirty('texFrame');
                    }
                },
                getFrame() {
                    if (self.__texFrame != null) return self.__texFrame;
                    const fc = Math.max(1, self.__texFrameCount | 0);
                    const dur = self.__texDuration > 0 ? self.__texDuration : 1.0;
                    const phase = ((self.__texElapsed % dur) + dur) % dur;
                    return Math.min(fc - 1, Math.floor((phase / dur) * fc));
                },
                play() {
                    self.__texControlled = true;
                    self.__texPlaying = true;
                    if (self.__texFrame == null) {
                        self.__texFrame = 0;
                    }
                    markDirty('texFrame');
                },
                pause() {
                    self.__texControlled = true;
                    self.__texPlaying = false;
                    if (self.__texFrame == null) {
                        self.__texFrame = this.getFrame();
                    }
                    markDirty('texFrame');
                },
                stop() {
                    self.__texControlled = true;
                    self.__texPlaying = false;
                    self.__texElapsed = 0.0;
                    if (self.__texFrame !== 0) {
                        self.__texFrame = 0;
                    }
                    markDirty('texFrame');
                },
                isPlaying() { return !!self.__texPlaying; },
                get frameCount() { return Math.max(1, self.__texFrameCount | 0); },
                get duration() { return self.__texDuration > 0 ? self.__texDuration : 1.0; },
            };
        },
        getLayer(n) { return globalThis.__weScene.getLayer(n); },
    };
    Object.setPrototypeOf(layer, globalThis.__weLayerDefaults);
    globalThis.__weLayers[name] = layer;
    globalThis.__weLayerList.push(layer);
    return layer;
};

// State a sound layer starts with, before any script runs.
globalThis.__weSetSoundState = function(name, playing, volume) {
    const l = globalThis.__weLayers[name];
    if (!l) return;
    l.__soundPlaying = playing;
    l.__volume = volume;
};

globalThis.__weSetSoundVolume = function(name, volume) {
    const l = globalThis.__weLayers[name];
    if (l) l.volume = volume;
};

// The player reports a change it made on its own, such as a track that ended.
globalThis.__weSetSoundPlaying = function(name, playing) {
    const l = globalThis.__weLayers[name];
    if (l) l.__soundPlaying = playing;
};

// Position of an animation. It advances with the time of the scene while it plays and is not held.
globalThis.__weClock = function(d) {
    const single = d.mode === 'single';
    const period = d.mode === 'mirror' ? d.length * 2 : d.length;
    let position = 0;
    let since = globalThis.engine.runtime;
    let rate = 1;
    let playing = !d.startPaused;
    let held = false;
    // Where its events were last looked for, and whether it has just been moved there.
    let seen = 0;
    let isMoved = true;
    const advances = () => playing && !held;
    // Frames played so far, before wrapping them to the length.
    const played = () => advances()
        ? position + (globalThis.engine.runtime - since) * d.fps * rate
        : position;
    const moveTo = (frame) => { position = frame; since = globalThis.engine.runtime; };
    const jumpTo = (frame) => { moveTo(frame); seen = frame; isMoved = true; };
    const isOver = () => single && (rate < 0 ? played() <= 0 : played() >= d.length);
    return {
        fps: d.fps,
        frameCount: d.length,
        duration: d.length / d.fps,
        get rate() { return rate; },
        set rate(v) { moveTo(played()); rate = Number(v) || 0; },
        play() {
            if (isOver()) jumpTo(rate < 0 ? d.length : 0);
            else moveTo(played());
            playing = true;
        },
        pause() { moveTo(played()); playing = false; },
        stop() { jumpTo(0); playing = false; },
        isPlaying() { return playing && !isOver(); },
        getFrame() {
            if (!(period > 0)) return 0;
            if (single) return Math.min(Math.max(played(), 0), d.length);
            const frame = ((played() % period) + period) % period;
            return frame > d.length ? period - frame : frame;
        },
        setFrame(frame) { jumpTo(Number(frame) || 0); },
        // The events that it has reached since the last call.
        __reached() {
            const from = seen;
            const now = single ? this.getFrame() : played();
            if (now === from || !(period > 0)) return [];
            const [low, high] = [Math.min(from, now), Math.max(from, now)];
            const passes = (frame) => (single
                ? low < frame && frame <= high
                : Math.floor((high - frame) / period) > Math.floor((low - frame) / period));
            const reached = d.events.filter(({ frame }) => (isMoved && frame === from)
                || passes(frame) || (d.mode === 'mirror' && passes(period - frame)));
            seen = now;
            isMoved = false;
            return reached;
        },
        __hold(v) { moveTo(played()); held = v; },
        // How many times it has reached the end.
        __ends() { return single ? Number(isOver()) : Math.floor(Math.abs(played()) / period); },
        // Where it is and how many frames it advances in a second.
        __motion() { return [played(), advances() ? d.fps * rate : 0]; },
    };
};

// Timelines with events, and the layers they are in.
globalThis.__weEventSources = [];

// Adds a timeline animation that scripts can reach with `getAnimation()`.
globalThis.__weAddTimeline = function(d) {
    const animation = globalThis.__weClock(d);
    animation.name = d.name;
    const isLinked = d.leader !== globalThis.__weTimelines.length;
    if (d.events.length > 0 && !isLinked) {
        globalThis.__weEventSources.push({ layer: d.layer, animation });
    }
    globalThis.__weTimelines.push({
        owner: d.owner,
        property: d.property,
        leader: d.leader,
        animation,
    });
};

// Calls `animationEvent()` in the scripts of a layer. What they return goes to their property.
globalThis.__weSendAnimationEvent = function(layerName, { name, frame }) {
    for (const rec of globalThis.__weScripts) {
        if (!rec || !rec.animationEvent || !rec.layer || rec.layer.__key !== layerName) continue;
        const layer = globalThis.__weLayers[rec.__layer];
        const value = layer && layer[rec.__property];
        try {
            const result = rec.animationEvent({ name, frame }, value);
            if (layer && result !== undefined) layer[rec.__property] = result;
        } catch (_) {}
    }
};

// Animation layers to look at in every frame: something happens when they end.
globalThis.__weWatchedAnimations = new Set();

// An animation layer, which plays a clip of a puppet. `config` has the members of an entry of
// `animationlayers` in a scene, and `source` is the number of that entry, unless a script adds it.
globalThis.__weAnimationLayer = function(layer, clip, config, source) {
    const added = source === undefined;
    const once = Boolean(config.once);
    const animation = globalThis.__weClock(once ? { ...clip, mode: 'single' } : clip);
    const callbacks = [];
    let visible = config.visible !== false;
    let blend = null;
    let ends = 0;
    // Until a script changes it, the scene decides how it plays.
    let controlled = added;
    const change = () => { controlled = true; layer.__markDirty('animations'); };
    const controls = Object.getOwnPropertyDescriptor(animation, 'rate');
    if (Number.isFinite(config.rate)) controls.set(config.rate);
    if (!visible) animation.__hold(true);
    for (const method of ['play', 'pause', 'stop', 'setFrame']) {
        const act = animation[method];
        animation[method] = (...args) => { act(...args); change(); };
    }
    Object.defineProperties(animation, {
        name: { value: String(config.name || ''), writable: true },
        rate: { get: controls.get, set(v) { controls.set(v); change(); } },
        visible: {
            get() { return visible; },
            set(v) {
                if (Boolean(v) === visible) return;
                visible = Boolean(v);
                animation.__hold(!visible);
                change();
            },
        },
        blend: {
            get() { return blend === null ? (Number.isFinite(config.blend) ? config.blend : 1) : blend; },
            set(v) { blend = Number(v) || 0; change(); },
        },
    });
    animation.additive = Boolean(config.additive);
    animation.addEndedCallback = (callback) => {
        if (typeof callback !== 'function') return;
        callbacks.push(callback);
        ends = animation.__ends();
        globalThis.__weWatchedAnimations.add(animation);
    };
    animation.__watch = () => {
        const before = ends;
        ends = animation.__ends();
        if (ends <= before) return;
        if (once) layer.destroyAnimationLayer(animation);
        for (const callback of callbacks) {
            try { callback(); } catch (_) {}
        }
    };
    animation.__state = () => {
        const [frame, speed] = animation.__motion();
        const { blendin = true, blendout = true, blendtime = 0.5 } = config;
        return {
            source: added ? null : source,
            clip: clip.id,
            additive: animation.additive,
            controlled,
            visible,
            blend: added ? animation.blend : blend,
            frame,
            speed,
            since: globalThis.engine.runtime,
            once,
            fadeIn: added && blendin ? blendtime : 0,
            fadeOut: added && blendout ? blendtime : 0,
        };
    };
    if (once) globalThis.__weWatchedAnimations.add(animation);
    return Object.setPrototypeOf(animation, globalThis.__weAnimationLayerDefaults);
};

// The clips that the puppets have, and the animation layers of the scene that play them.
globalThis.__weSetPuppets = function(json) {
    for (const { name, bones, clips, layers } of JSON.parse(json)) {
        const layer = globalThis.__weLayers[name];
        if (!layer) continue;
        layer.__bones = bones.map(([name, parent]) => ({ name, parent, transform: new Mat4() }));
        layer.__clips = clips;
        layer.__animationList = layers.map((config) => {
            const clip = clips.find((c) => c.id === config.clip);
            return globalThis.__weAnimationLayer(layer, clip, config, config.source);
        });
    }
};

// Where some puppets are in the scene, and each of their bones from its parent.
globalThis.__weSetPoses = function(json) {
    for (const [name, place, bones] of JSON.parse(json)) {
        const layer = globalThis.__weLayers[name];
        if (!layer) continue;
        layer.__place = new Mat4(place);
        layer.__bones.forEach((bone, index) => { bone.transform = new Mat4(bones[index]); });
    }
};

// Finds a timeline by its name or by the property it animates. One that is linked to another is
// played through that other one.
globalThis.__weFindTimeline = function(owner, name) {
    if (name == null || name === '') return null;
    const list = globalThis.__weTimelines;
    const found = list.find(t => t.owner === owner && (t.property === name || t.animation.name === name));
    return found ? list[found.leader].animation : null;
};

globalThis.__weTimelineFrames = function() {
    const list = globalThis.__weTimelines;
    return list.map(t => list[t.leader].animation.getFrame());
};

// Registers an effect whose visibility has a script.
globalThis.__weAddEffect = function(layerName, index, visible) {
    const { __effectList: list } = globalThis.__weLayers[layerName] || {};
    const effect = list && list[index];
    globalThis.__weEffects.push(effect || globalThis.__weEffect({ name: '', visible }, () => {}));
};

// Object a script sees as `thisObject`: its layer, but `getAnimation()` finds the timeline of the
// property the script belongs to, and for an effect `visible` is the one of the effect.
globalThis.__weBindObject = function(layer, owner, property, effectIndex) {
    const own = Object.create(null);
    own.getAnimation = function(name) {
        return globalThis.__weFindTimeline(owner, name == null ? property : name) || layer.getAnimation(name);
    };
    const effect = globalThis.__weEffects[effectIndex];
    if (effect) {
        Object.defineProperty(own, 'visible', {
            get() { return effect.visible; },
            set(v) { effect.visible = Boolean(v); },
        });
    }
    return new Proxy(layer, {
        get(target, key) { return key in own ? own[key] : target[key]; },
        set(target, key, value) {
            if (key in own) own[key] = value;
            else target[key] = value;
            return true;
        },
    });
};

// Runs the script on the visibility of an effect and returns whether the effect is shown.
globalThis.__weStepEffect = function(script, effectIndex) {
    const effect = globalThis.__weEffects[effectIndex];
    const rec = globalThis.__weScripts[script];
    if (rec && rec.update) {
        const shown = rec.update(effect.visible);
        if (shown !== undefined) effect.visible = Boolean(shown);
    }
    return effect.visible;
};

globalThis.__weSetLayerTexAnim = function(name, frameCount, duration) {
    const l = globalThis.__weLayers[name];
    if (!l) return;
    l.__texFrameCount = Math.max(1, Math.floor(Number(frameCount) || 1));
    l.__texDuration = Math.max(1.0 / 120.0, Number(duration) || 1.0);
};

globalThis.__weTakeLayerMutations = function() {
    const keys = Object.keys(globalThis.__weMutatedLayers);
    if (keys.length === 0) return null;
    const out = [];
    for (let i = 0; i < keys.length; i++) {
        const k = keys[i];
        const l = globalThis.__weLayers[k];
        if (!l) continue;
        const change = { name: k };
        for (const property in globalThis.__weMutatedLayers[k]) {
            const v = l['__' + property];
            change[property] = v instanceof Vec3 ? [v.x, v.y, v.z] : v;
        }
        out.push(change);
    }
    globalThis.__weMutatedLayers = Object.create(null);
    return JSON.stringify(out);
};

// Values that timelines gave to a layer. They are not changes made by a script.
globalThis.__weSetLayerValues = function(name, json) {
    const layer = globalThis.__weLayers[name];
    if (!layer) return;
    const values = JSON.parse(json);
    for (const property in values) {
        const value = values[property];
        layer['__' + property] = Array.isArray(value) ? new Vec3(...value) : value;
    }
};

globalThis.__weTakeSceneOps = function() {
    if (globalThis.__weLayerOps.length === 0 && globalThis.__weSoundOps.length === 0
        && !globalThis.__weCameraChanged && !globalThis.__weSettingsChanged
        && !globalThis.__weReadPuppetsChanged) {
        return null;
    }
    const payload = {
        layerOps: globalThis.__weLayerOps,
        soundOps: globalThis.__weSoundOps,
        camera: globalThis.__weCameraChanged ? globalThis.__weCamera : null,
        settings: globalThis.__weSettingsChanged ? globalThis.__weSettings : null,
        readPuppets: globalThis.__weReadPuppetsChanged ? globalThis.__weReadPuppets : null,
    };
    globalThis.__weCameraChanged = false;
    globalThis.__weSettingsChanged = false;
    globalThis.__weReadPuppetsChanged = false;
    globalThis.__weLayerOps = [];
    globalThis.__weSoundOps = [];
    return JSON.stringify(payload);
};

globalThis.engine = {
    frametime: 1.0 / 60.0,
    runtime: 0.0,
    canvasSize: new Vec2(1920, 1080),
    screenResolution: new Vec2(1920, 1080),
    userProperties: {},
    AUDIO_RESOLUTION_16: 16,
    AUDIO_RESOLUTION_32: 32,
    AUDIO_RESOLUTION_64: 64,
    isDesktop() { return true; },
    isDesktopDevice() { return true; },
    isMobileDevice() { return false; },
    isWallpaper() { return true; },
    isScreensaver() { return false; },
    isRunningInEditor() { return false; },
    isLandscape() { return this.canvasSize.x >= this.canvasSize.y; },
    isPortrait() { return this.canvasSize.y > this.canvasSize.x; },
    openUserShortcut() {},
    vram: 4096,
    get timeOfDay() {
        if (globalThis.__weLoading) return 0;
        const d = new Date();
        return (d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds() + d.getMilliseconds() * 0.001) / 86400.0;
    },
    registerAsset(path) { return String(path || ''); },
    registerAudioBuffers(resolution) {
        const n = resolution === 64 ? 64 : (resolution === 32 ? 32 : 16);
        const buf = {
            resolution: n,
            left: new Array(n).fill(0),
            right: new Array(n).fill(0),
            average: new Array(n).fill(0),
        };
        globalThis.__weAudioBuffers.push(buf);
        return buf;
    },
    setTimeout(cb, delayMs) {
        if (typeof cb !== 'function') return function() {};
        const id = globalThis.__weNextTimerId++;
        const triggerAt = globalThis.engine.runtime + Math.max(0, Number(delayMs) || 0) * 0.001;
        const entry = { id, cb, triggerAt, intervalSec: 0, cancelled: false };
        globalThis.__weTimers.push(entry);
        return function() { entry.cancelled = true; };
    },
    setInterval(cb, intervalMs) {
        if (typeof cb !== 'function') return function() {};
        const id = globalThis.__weNextTimerId++;
        const intervalSec = Math.max(0.001, (Number(intervalMs) || 1) * 0.001);
        const entry = {
            id,
            cb,
            triggerAt: globalThis.engine.runtime + intervalSec,
            intervalSec,
            cancelled: false,
        };
        globalThis.__weTimers.push(entry);
        return function() { entry.cancelled = true; };
    },
};

globalThis.input = {
    cursorWorldPosition: new Vec3(0, 0, 0),
    cursorScreenPosition: new Vec2(0, 0),
    cursorLeftDown: false,
};

if (typeof globalThis.console === 'undefined') {
    globalThis.console = {
        log() {},
        warn() {},
        error() {},
        info() {},
        debug() {},
    };
}

globalThis.__weTickFrame = function(frametime, runtime, cx, cy, cz) {
    globalThis.engine.frametime = frametime;
    globalThis.engine.runtime = runtime;
    globalThis.input.cursorWorldPosition.x = cx;
    globalThis.input.cursorWorldPosition.y = cy;
    globalThis.input.cursorWorldPosition.z = cz;
    const cw = Math.max(globalThis.engine.canvasSize.x || 1, 1);
    const ch = Math.max(globalThis.engine.canvasSize.y || 1, 1);
    globalThis.input.cursorScreenPosition.x = cx / cw;
    globalThis.input.cursorScreenPosition.y = cy / ch;

    const layers = globalThis.__weLayerList;
    for (let i = 0; i < layers.length; i++) {
        const l = layers[i];
        if (l.__texFrameCount > 1 && l.__texPlaying) {
            const dur = l.__texDuration > 0 ? l.__texDuration : 1.0;
            l.__texElapsed = (l.__texElapsed + Math.max(0, frametime)) % dur;
            if (l.__texControlled) {
                const fc = l.__texFrameCount | 0;
                const f = Math.min(fc - 1, Math.floor((l.__texElapsed / dur) * fc));
                if (l.__texFrame !== f) {
                    l.__texFrame = f;
                    l.__markDirty('texFrame');
                }
            }
        }
    }

    for (const animation of globalThis.__weWatchedAnimations) animation.__watch();
    for (const { layer, animation } of globalThis.__weEventSources) {
        for (const event of animation.__reached()) globalThis.__weSendAnimationEvent(layer, event);
    }

    const timers = globalThis.__weTimers;
    if (timers.length > 0) {
        const remaining = [];
        for (let i = 0; i < timers.length; i++) {
            const t = timers[i];
            if (t.cancelled) continue;
            if (runtime >= t.triggerAt) {
                try { t.cb(); } catch (_) {}
                if (!t.cancelled && t.intervalSec > 0) {
                    t.triggerAt = runtime + t.intervalSec;
                    remaining.push(t);
                }
            } else {
                remaining.push(t);
            }
        }
        globalThis.__weTimers = remaining;
    }
};

globalThis.__weUpdateAudioBuffers = function(left64, right64) {
    const bufs = globalThis.__weAudioBuffers;
    for (let b = 0; b < bufs.length; b++) {
        const buf = bufs[b];
        const n = buf.resolution;
        const step = 64 / n;
        for (let i = 0; i < n; i++) {
            let l = 0, r = 0;
            for (let k = 0; k < step; k++) {
                const idx = i * step + k;
                l += left64[idx] || 0;
                r += right64[idx] || 0;
            }
            l /= step;
            r /= step;
            buf.left[i] = l;
            buf.right[i] = r;
            buf.average[i] = 0.5 * (l + r);
        }
    }
};

globalThis.__weHasAudioBuffers = function() {
    return globalThis.__weAudioBuffers.length > 0;
};

globalThis.__weHasMediaListeners = function() {
    for (let i = 0; i < globalThis.__weScripts.length; i++) {
        const rec = globalThis.__weScripts[i];
        if (rec && (rec.mediaPropertiesChanged || rec.mediaThumbnailChanged || rec.mediaPlaybackChanged || rec.mediaTimelineChanged || rec.mediaStatusChanged)) {
            return true;
        }
    }
    return false;
};

// Tells every script what changed in the media that is playing. Parts that stayed the same are
// missing from `change`.
globalThis.__weDispatchMedia = function(change) {
    const { status, properties, thumbnail, playback, timeline } = change;
    for (const rec of globalThis.__weScripts) {
        if (!rec) continue;
        const send = (handler, event) => {
            if (event && rec[handler]) {
                try { rec[handler](event); } catch (_) {}
            }
        };
        send('mediaStatusChanged', status);
        send('mediaPropertiesChanged', properties);
        send('mediaThumbnailChanged', thumbnail && {
            hasThumbnail: thumbnail.hasThumbnail,
            primaryColor: new Vec3(...thumbnail.primaryColor),
            secondaryColor: new Vec3(...thumbnail.secondaryColor),
            tertiaryColor: new Vec3(...thumbnail.tertiaryColor),
            textColor: new Vec3(...thumbnail.textColor),
            highContrastColor: new Vec3(...thumbnail.highContrastColor),
        });
        send('mediaPlaybackChanged', playback && {
            state: playback.state,
            isPlaying() { return playback.state === 1; },
            isPaused() { return playback.state === 2; },
            isStopped() { return playback.state === 0; },
        });
        send('mediaTimelineChanged', timeline);
    }
};

const __weCursorEvents = [
    'cursorDown', 'cursorUp', 'cursorClick', 'cursorMove', 'cursorEnter', 'cursorLeave',
];

globalThis.__weSetCursorButton = function(down) {
    globalThis.input.cursorLeftDown = down;
};

// Sends an event to the scripts of some layers. Each one is `[key, x, y]`, with the position of the
// cursor from the top left corner of the layer.
globalThis.__weSendCursorEvent = function(type, json) {
    const { world, layers } = JSON.parse(json);
    globalThis.input.cursorWorldPosition = new Vec3(...world);
    for (const [key, x, y] of layers) {
        for (const rec of globalThis.__weScripts) {
            if (!rec || !rec[type] || !rec.layer || rec.layer.__key !== key) continue;
            const event = {
                worldPosition: new Vec3(...world),
                localPosition: new Vec3(x, y, 0),
                rawPosition: new Vec2(world[0], world[1]),
                hitBox: undefined,
            };
            try { rec[type](event); } catch (_) {}
        }
    }
};

const __weListensToCursor = (rec) => rec && rec.layer && __weCursorEvents.some(type => rec[type]);

globalThis.__weHasCursorHandlers = function() {
    return globalThis.__weScripts.some(__weListensToCursor);
};

// Layers with scripts that listen to the cursor.
globalThis.__weCursorLayers = function() {
    const layers = globalThis.__weScripts.filter(__weListensToCursor).map(rec => rec.layer.__key);
    return JSON.stringify(layers);
};

// What `shared` keeps, without what has no text form, such as layers.
globalThis.__weSharedValues = function() {
    const values = Object.entries(globalThis.shared).filter(([, value]) => {
        try { return JSON.stringify(value) !== undefined; } catch (_) { return false; }
    });
    return JSON.stringify(Object.fromEntries(values));
};

globalThis.__weSetLayerSizes = function(json) {
    for (const [name, width, height] of JSON.parse(json)) {
        const layer = globalThis.__weLayers[name];
        if (layer) layer.size = new Vec2(width, height);
    }
};

// Scripts can read from any layer the value of a property that another script computes.
globalThis.__weShareValue = function(rec, value) {
    const layer = globalThis.__weLayers[rec.__layer];
    const changes = globalThis.__weMutatedLayers[rec.__layer];
    // What a script has just set on the layer counts more.
    if (!layer || value == null || (changes && changes[rec.__property])) return;
    const key = '__' + rec.__property;
    const old = layer[key];
    if (old instanceof Vec3) layer[key] = new Vec3(value);
    else if (typeof old === typeof value) layer[key] = value;
};

// Returns the new value of the property, if `init()` changes it.
globalThis.__weEvalInit = function(id, initialVal) {
    const rec = globalThis.__weScripts[id];
    if (!rec) return undefined;
    const res = rec.init ? rec.init(initialVal) : undefined;
    if (res !== undefined) globalThis.__weShareValue(rec, res);
    if (rec.applyUserProperties) {
        try { rec.applyUserProperties(globalThis.engine.userProperties || {}); } catch (_) {}
    }
    return res;
};

globalThis.__weEvalUpdate = function(id, currentVal) {
    const rec = globalThis.__weScripts[id];
    if (!rec || !rec.update) return currentVal;
    globalThis.__weShareValue(rec, currentVal);
    const res = rec.update(currentVal);
    if (res === undefined) return currentVal;
    globalThis.__weShareValue(rec, res);
    return res;
};
"#;

/// Transforms Wallpaper Engine ES-module SceneScript source into an isolated
/// IIFE factory function `(function(thisLayer, thisScene, thisObject, __propOverrides) { ... })`.
#[must_use]
pub(crate) fn wrap_scenescript_factory(source: &str) -> String {
    let body = module_to_body(source);
    format!(
        "(function(thisLayer, thisScene, thisObject, __propOverrides) {{\n\
         'use strict';\n\
         const createScriptProperties = function() {{ return globalThis.__createScriptPropertiesWithOverrides(__propOverrides); }};\n\
         {body}\n\
         if (typeof scriptProperties === 'object' && scriptProperties !== null && __propOverrides) {{\n\
             for (const __k in __propOverrides) {{\n\
                 if (Object.prototype.hasOwnProperty.call(__propOverrides, __k) && !Object.prototype.hasOwnProperty.call(scriptProperties, __k)) {{\n\
                     scriptProperties[__k] = __propOverrides[__k];\n\
                 }}\n\
             }}\n\
         }}\n\
         return {{\n\
             init: typeof init === 'function' ? init : null,\n\
             update: typeof update === 'function' ? update : null,\n\
             cursorDown: typeof cursorDown === 'function' ? cursorDown : null,\n\
             cursorUp: typeof cursorUp === 'function' ? cursorUp : null,\n\
             cursorClick: typeof cursorClick === 'function' ? cursorClick : null,\n\
             cursorMove: typeof cursorMove === 'function' ? cursorMove : null,\n\
             cursorEnter: typeof cursorEnter === 'function' ? cursorEnter : null,\n\
             cursorLeave: typeof cursorLeave === 'function' ? cursorLeave : null,\n\
             layer: thisLayer,\n\
             mediaPropertiesChanged: typeof mediaPropertiesChanged === 'function' ? mediaPropertiesChanged : null,\n\
             mediaThumbnailChanged: typeof mediaThumbnailChanged === 'function' ? mediaThumbnailChanged : null,\n\
             mediaPlaybackChanged: typeof mediaPlaybackChanged === 'function' ? mediaPlaybackChanged : null,\n\
             mediaTimelineChanged: typeof mediaTimelineChanged === 'function' ? mediaTimelineChanged : null,\n\
             mediaStatusChanged: typeof mediaStatusChanged === 'function' ? mediaStatusChanged : null,\n\
             applyUserProperties: typeof applyUserProperties === 'function' ? applyUserProperties : null,\n\
             animationEvent: typeof animationEvent === 'function' ? animationEvent : null,\n\
         }};\n\
         }})"
    )
}
