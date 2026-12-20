import QtQuick
import QtQuick.Layouts
import Hyperbox
import Hyperbox.Ui

// Add or edit a custom CalDAV calendar connection (for example Radicale, Nextcloud, or a
// self-hosted server). Opens either as a standalone calendar account (`accountId < 0`) or to
// attach/edit the CalDAV calendar of an existing non-OAuth mail account (`accountId >= 0`).
Item {
    id: root

    property real accountId: -1
    property bool editingExisting: false
    property bool busy: false
    property string bannerText: ""
    property string bannerTone: "danger"
    readonly property bool open: dialog.visible

    signal connected(real id, string name, var calendars)

    function clearErrors() {
        nameField.error = ""
        urlField.error = ""
        userField.error = ""
        passwordField.error = ""
        bannerText = ""
    }

    function openNew() {
        accountId = -1
        editingExisting = false
        busy = false
        nameField.text = ""
        urlField.text = ""
        userField.text = ""
        passwordField.text = ""
        clearErrors()
        dialog.open()
        Qt.callLater(() => urlField.input.forceActiveFocus(Qt.OtherFocusReason))
    }

    function openForAccount(account) {
        accountId = account.id
        editingExisting = !!account.calendar
        busy = false
        nameField.text = ""
        urlField.text = account.caldavUrl || ""
        userField.text = account.caldavUser || account.mailUser || account.address || ""
        passwordField.text = ""
        clearErrors()
        dialog.open()
        Qt.callLater(() => (urlField.text === "" ? urlField : passwordField).input.forceActiveFocus(Qt.OtherFocusReason))
    }

    function normalizedUrl(raw) {
        const trimmed = raw.trim()
        if (trimmed === "") return ""
        return trimmed.includes("://") ? trimmed : "https://" + trimmed
    }

    function submit() {
        if (busy) return
        clearErrors()
        const url = normalizedUrl(urlField.text)
        const user = userField.text.trim()
        const password = passwordField.text.trim()
        if (url === "") {
            urlField.error = qsTr("Enter the calendar address.")
            urlField.input.forceActiveFocus(Qt.OtherFocusReason)
            return
        }
        if (user === "") {
            userField.error = qsTr("Enter a user name.")
            userField.input.forceActiveFocus(Qt.OtherFocusReason)
            return
        }
        if (password === "") {
            passwordField.error = qsTr("Enter a password.")
            passwordField.input.forceActiveFocus(Qt.OtherFocusReason)
            return
        }
        busy = true
        AccountSetup.saveCaldavCalendar(
            JSON.stringify({
                account: root.accountId,
                name: nameField.text.trim(),
                url: url,
                user: user
            }),
            passwordField.text
        )
    }

    Connections {
        target: AccountSetup
        enabled: dialog.visible
        function onCaldavCalendarSaved(json) {
            root.busy = false
            const answer = JSON.parse(json)
            if (answer.ok) {
                dialog.close()
                root.connected(answer.id, answer.name, answer.calendars || [])
                return
            }
            switch (answer.kind) {
            case "invalid":
                urlField.error = qsTr("Enter a valid https:// address (or http://localhost for a local server).")
                urlField.input.forceActiveFocus(Qt.OtherFocusReason)
                break
            case "not_calendar":
                urlField.error = answer.host
                    ? qsTr("%1 answered, but it has no calendars. Check the address.").arg(answer.host)
                    : qsTr("No calendars were found at this address.")
                urlField.input.forceActiveFocus(Qt.OtherFocusReason)
                break
            case "password":
                passwordField.error = qsTr("The server did not accept this user name or password.")
                passwordField.input.forceActiveFocus(Qt.OtherFocusReason)
                break
            case "offline":
                root.bannerTone = "warning"
                root.bannerText = qsTr("Hyperbox could not reach the server. Check the address and your connection.")
                break
            case "keyring":
                root.bannerTone = "danger"
                root.bannerText = qsTr("Hyperbox keeps your password in the system keyring, but no keyring is running.")
                break
            case "duplicate":
                root.bannerTone = ""
                root.bannerText = qsTr("This CalDAV calendar is already in Hyperbox.")
                break
            default:
                root.bannerTone = "danger"
                root.bannerText = qsTr("Hyperbox could not save the calendar. Try again.")
                break
            }
        }
    }

    Dialog {
        id: dialog
        cardWidth: 420
        closeOnConfirm: false
        busy: root.busy
        busyText: qsTr("Connecting…")
        confirmText: qsTr("Connect")
        title: root.accountId < 0 ? qsTr("Add CalDAV calendar")
            : root.editingExisting ? qsTr("Edit CalDAV connection")
            : qsTr("Connect CalDAV calendar")
        body: qsTr("Paste an individual calendar URL to add one calendar, or a server URL to add all of its calendars.")
        onAccepted: root.submit()

        fields: [
            TextField {
                id: nameField
                objectName: "caldavNameField"
                visible: root.accountId < 0
                Layout.fillWidth: true
                label: qsTr("Name")
                placeholderText: qsTr("Radicale (optional)")
                readOnly: root.busy
                onTextChanged: error = ""
            },
            TextField {
                id: urlField
                objectName: "caldavUrlField"
                Layout.fillWidth: true
                label: qsTr("Calendar address")
                icon: "calendar"
                placeholderText: "https://dav.example.com/user/calendar/"
                hint: qsTr("Works with Radicale, Nextcloud and other CalDAV servers.")
                readOnly: root.busy
                onTextChanged: error = ""
            },
            TextField {
                id: userField
                objectName: "caldavUserField"
                Layout.fillWidth: true
                label: qsTr("User name")
                placeholderText: "admin"
                readOnly: root.busy
                onTextChanged: error = ""
            },
            TextField {
                id: passwordField
                objectName: "caldavPasswordField"
                Layout.fillWidth: true
                label: qsTr("Password")
                icon: "lock"
                echoMode: TextInput.Password
                readOnly: root.busy
                onTextChanged: error = ""
            },
            Banner {
                visible: root.bannerText !== ""
                Layout.fillWidth: true
                tone: root.bannerTone
                icon: root.bannerTone === "warning" ? "wifi-off" : "alert"
                text: root.bannerText
            }
        ]
    }
}
