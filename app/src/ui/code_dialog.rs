//! The dialog that takes the service code the head unit is asking for.

use super::*;

impl Draw<'_> {
    pub(super) fn code_dialog(
        &mut self,
        area: A,
        length: CodeLength,
        code: &str,
        paste_failed: bool,
    ) {
        let p = self.palette;
        let x = area.x + 24.;
        let y = area.y;
        let width = area.w - 48.;
        self.text(
            A::new(x, y + 19., width - 46., 31.),
            self.t("Service code", "Сервисный код"),
            23,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(x, y + 55., width, 24.),
            self.t(
                "Enter the code supplied by your service provider.",
                "Введите код, выданный сервисом.",
            ),
            13,
            false,
            p.muted,
            Left,
        );
        self.text(
            A::new(x, y + 92., width, 22.),
            self.t("Code length", "Длина кода"),
            12,
            true,
            p.muted,
            Left,
        );
        self.code_length_options(A::new(x, y + 117., width, 37.), length);
        self.field(
            A::new(x, y + 174., width - 120., 41.),
            Action::ServiceCode,
            code,
            self.t("Letters and digits", "Буквы и цифры"),
        );
        self.choice(
            A::new(area.right() - 132., y + 174., 108., 41.),
            Action::CodePaste,
            self.t("Paste", "Вставить"),
            false,
            13,
        );
        let (hint, color) = match length.exact() {
            _ if paste_failed => (
                self.t(
                    "Paste a code of up to 32 letters and digits.",
                    "В буфере должен быть код из букв и цифр длиной до 32.",
                )
                .to_owned(),
                p.bad,
            ),
            _ if code.is_empty() => (
                self.t(
                    "The code clears when you close this dialog.",
                    "Код очищается при закрытии окна.",
                )
                .to_owned(),
                p.muted,
            ),
            Some(expected) if code.len() != expected => (
                format!(
                    "{} {} / {expected}",
                    self.t("Characters:", "Символов:"),
                    code.len()
                ),
                p.warning,
            ),
            _ => (
                self.t(
                    "Length matches the selected format.",
                    "Длина соответствует выбранному формату.",
                )
                .to_owned(),
                p.good,
            ),
        };
        self.text(
            A::new(x, y + 222., width, 23.),
            &hint,
            13,
            false,
            color,
            Left,
        );
        self.button(
            A::new(x, y + 263., 131., 40.),
            Action::CodeClear,
            self.t("Clear code", "Очистить"),
            false,
            !code.is_empty() || paste_failed,
            13,
        );
        self.choice(
            A::new(area.right() - 155., y + 263., 131., 40.),
            Action::DialogClose,
            self.t("Done", "Готово"),
            true,
            13,
        );
    }

    pub(super) fn code_length_options(&mut self, area: A, selected: CodeLength) {
        let options = [
            (CodeLength::Six, "6"),
            (CodeLength::Eight, "8"),
            (CodeLength::Twelve, "12"),
            (CodeLength::Any, self.t("Any", "Любая")),
        ];
        let width = (area.w - 24.) / 4.;
        for (index, (option, label)) in options.into_iter().enumerate() {
            self.choice(
                A::new(area.x + index as f32 * (width + 8.), area.y, width, area.h),
                Action::CodeLength(option),
                label,
                option == selected,
                12,
            );
        }
    }
}
