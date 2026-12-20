import QtQuick
import QtQuick.Layouts
import Hyperbox.Ui

// Settings › Accounts › one account (Hyperbox Screens, page Settings; the fix cards from artboards
// FixOutlookImap, FixFastmailPlan, FixAdminConsent and FixBridgeCert): "‹ Accounts", the avatar,
// name and address, then the groups Account (name, color), Sign-in (the provider's rows, a fix
// card, the paused services), the sending groups (AccountSending: your name, aliases,
// signatures), Notifications (a link to the account's choice) and Remove. The owner saves:
//     AccountPage { account: …; accounts: …; onRenamed: name => …; onColorChosen: tone => … }
// Name: Enter or leaving the field saves; Enter on an empty field says "Enter a name." and keeps
// the focus; leaving it empty, or Esc, puts the saved name back with no error.
SettingsPage {
    id: root

    // { id, tone, name, address, provider: google | microsoft | fastmail | icloud | yahoo |
    // proton | generic, providerName, signIn: google | microsoft | password, server, mailHost,
    // sendHost, mailPort, sendPort, calendar, help: { settings, plans } } (MailService.accountsJson).
    required property var account
    // Every account, for the marks in use.
    required property var accounts
    // "Sign in again" runs.
    property bool signingIn: false
    // The account's issuer ended its sign-in: "Sign in again" is the primary action.
    property bool signInExpired: false
    // The account's sync state, with its `fix` and `blocked` (MailService.accountStatesJson),
    // or null.
    property var syncState: null
    // The browser sign-in waits for Microsoft (its page is open at `signInUrl`).
    property bool signInWaiting: false
    property string signInUrl
    // The account's notification choice, as the New mail row says it.
    property string notifyText
    // The account's calendars, for the Services row.
    property int calendars: 0

    // The card for what the account needs: outlookImap | fastmailPlan |
    // adminConsent | bridgeCert, else "". A fix that runs keeps its card: the account syncs (no card)
    // before it answers.
    property string fix: ""
    readonly property string liveFix: syncState?.fix ?? ""
    onLiveFixChanged: if (liveFix !== "" || !(checking || signingIn)) fix = liveFix
    onSigningInChanged: if (!signingIn && !checking) fix = liveFix
    readonly property var blocked: syncState?.blocked ?? ({})
    // A Microsoft account sends through Microsoft: its organization turned off SMTP
    // (FixSmtpOff). Information only: the Sending row says it.
    readonly property bool graphSend: syncState?.graphSend ?? false
    // The card's step: "" | password (Fastmail's field is open) | checking | refused |
    // offline | failed (the answers of fixFinished).
    property string fixStep: ""
    // When "Try again" was last answered, for "Checked at …".
    property string checkedAt: ""
    readonly property bool checking: fixStep === "checking"
    onFixChanged: if (fix === "") fixStep = ""
    // FixBridgeCert: the certificates (MailService.bridgeCertificates: { was, now, launcher }),
    // and "Do not trust" (the block stays; the mail view's banner goes).
    property var bridgeFacts: null
    readonly property bool declined: syncState?.declined ?? false
    readonly property bool bridgeFailed: fix === "bridgeCert" && ["offline", "failed"].includes(fixStep)
    // The card that shows: the Bridge card or the others.
    readonly property Item card: fix === "bridgeCert" ? bridgeCard : fixCard

    readonly property bool calendarOnly: account.calendarOnly === true
    property int mailAccountCount: accounts.length
    readonly property bool google: !calendarOnly && account.signIn === "google"
    readonly property bool microsoft: !calendarOnly && account.signIn === "microsoft"
    readonly property bool proton: !calendarOnly && account.provider === "proton"
    readonly property bool imap: !calendarOnly && !google && !microsoft && !proton
    readonly property string providerName: calendarOnly ? qsTr("CalDAV")
        : account.providerName || (({
        google: qsTr("Google"), microsoft: qsTr("Microsoft"), fastmail: qsTr("Fastmail"),
        icloud: qsTr("iCloud"), yahoo: qsTr("Yahoo"), proton: qsTr("Proton Mail Bridge")
    })[account.provider] ?? qsTr("IMAP"))
    // The other accounts' names by color, for the swatches' tooltips, and their marks.
    readonly property var usedBy: {
        const used = {}
        for (const a of accounts)
            if (a.id !== account.id) used[a.tone] = a.name
        return used
    }
    readonly property var usedMarks: {
        const used = {}
        for (const a of accounts)
            if (a.id !== account.id) used[a.tone] = { iconPath: a.iconPath ?? "", letter: a.letter ?? "" }
        return used
    }

    // For tst_Settings.qml.
    readonly property alias nameField: nameField
    readonly property alias swatches: swatches
    readonly property alias iconPicker: iconPicker
    readonly property Item signInButton: root.fix !== "" ? root.card.actionButton(root.fix === "adminConsent" ? 1 : 0)
        : root.microsoft ? microsoftSignIn : signIn
    readonly property alias microsoftSignInRow: microsoftSignInRow
    readonly property alias removeButton: remove
    readonly property alias fixCard: fixCard
    readonly property alias bridgeCard: bridgeCard
    readonly property alias passwordField: passwordField
    readonly property alias approvalLink: approvalLink
    readonly property alias services: services
    readonly property alias sending: sending

    signal renamed(string name)
    // The icon library's search: query → [{ name, label, path }] (MailService.searchIcons).
    property var iconSearch: query => []
    signal colorChosen(int tone)
    // An icon from the library; "" for the first letter.
    signal iconChosen(string name)
    // Privacy › Gravatar photos: the picker offers a fetch only while it is on.
    property bool gravatar: false
    property bool avatarFetching: false
    property string avatarNote: ""
    readonly property real avatarAccountId: account?.id ?? -1
    onAvatarAccountIdChanged: {
        avatarFetching = false
        avatarNote = ""
    }
    signal avatarUsed()
    signal avatarFileChosen(string file)
    signal avatarCleared()
    signal avatarFetchRequested()
    // "Show in Unified Inbox" turned on or off (`account.unified`).
    signal unifiedToggled(bool on)
    // The "Archive folder" choice (MailService.archiveFolders): { automatic, chosen: { id, name }
    // or null, gone, folders: [{ id, name }] }; null while it is read. It shows where the account
    // has `archivePicker`.
    property var archiveFacts: null
    // A folder chosen by its remote id; "" for Automatic.
    signal archiveFolderChosen(string id)
    // The choices: Automatic with the folder Hyperbox found, the chosen folder when it left the
    // server, then the account's folders. A name that two folders share shows the folder's path.
    readonly property var archiveOptions: {
        const facts = archiveFacts
        if (!facts) return []
        const options = [{ value: "", label: facts.automatic !== ""
            ? qsTr("Automatic · %1").arg(facts.automatic) : qsTr("Automatic · None") }]
        if (facts.gone) options.push({ value: facts.chosen.id, label: qsTr("%1 · Not on the server").arg(facts.chosen.name), disabled: true })
        const names = {}
        for (const f of facts.folders) names[f.name] = (names[f.name] ?? 0) + 1
        for (const f of facts.folders)
            options.push({ value: f.id, label: f.name, detail: names[f.name] > 1 ? f.id : "" })
        return options
    }
    readonly property alias archiveSelect: archiveSelect
    // Sending (AccountSending): the name people see, an alias added, renamed or removed, a
    // signature, Gmail's list.
    signal senderNameSaved(string name)
    signal identitySaved(string address, string name)
    signal identityRemoved(string address)
    signal signatureSwitchesSaved(string address, bool forReplies, bool aboveQuote)
    signal signatureRemoved(string address)
    // The signature window for `address`, which starts from `name`.
    signal signatureWindowRequested(string address, string name)
    signal importClicked()
    // Gmail's list is read.
    property bool importing: false
    signal signInAgain()
    signal connectCaldavRequested()
    signal disconnectCalendarRequested()
    signal removeClicked()
    signal openNotifications()
    // The card's actions: a page of the provider; Cancel while the browser waits; a new app
    // password; "Try again" on the blocked services.
    signal openUrl(string url)
    signal cancelSignIn()
    signal changePassword(string password)
    signal retryBlocked()
    // FixBridgeCert's actions.
    // `fingerprint`: the new certificate the card shows; the backend trusts only that one.
    signal trustCertificate(string fingerprint)
    signal declineCertificate()
    signal openBridge()

    // Focus on the card's first action (the banner's "Fix" opens this page). The Bridge card
    // makes its buttons again when its facts come (Open Bridge or not): the focus waits for them.
    property bool focusWaits: false
    function focusFix() {
        focusWaits = fix === "bridgeCert" && bridgeFacts === null
        if (fix !== "" && card.actionButton(0)) card.actionButton(0).forceActiveFocus(Qt.TabFocusReason)
    }
    onBridgeFactsChanged: if (focusWaits && bridgeFacts !== null) Qt.callLater(focusFix)
    // The answer to changePassword, retryBlocked or the sign-in again of a card.
    function fixAnswered(state) {
        checkedAt = new Date().toLocaleTimeString(Format.locale, Locale.ShortFormat)
        if (state === "done") {
            fixStep = ""
            fix = liveFix
            return
        }
        // Bridge refused another certificate since the card read it: nothing is trusted, and
        // the card shows the new one (the page reads it again).
        if (state === "changed") {
            fixStep = ""
            focusFix()
            return
        }
        fixStep = state
        // The focus stays on the action that failed (HelpCard README).
        Qt.callLater(() => {
            if (fix === "fastmailPlan") passwordField.input.forceActiveFocus(Qt.OtherFocusReason)
            // The ring shows (artboards: failed).
            else if (card.actionButton(0)) card.actionButton(0).forceActiveFocus(Qt.TabFocusReason)
        })
    }
    function openPassword() {
        fixStep = "password"
        passwordField.text = ""
        Qt.callLater(() => passwordField.input.forceActiveFocus(Qt.OtherFocusReason))
    }
    function submitPassword() {
        if (passwordField.text === "" || checking) return
        fixStep = "checking"
        changePassword(passwordField.text)
    }
    function closePassword() {
        fixStep = ""
        passwordField.text = ""
        Qt.callLater(() => fixCard.actionButton(0)?.forceActiveFocus(Qt.OtherFocusReason))
    }

    // Saves a changed name; an empty one is refused (`enter`) or put back (leaving the field).
    function commitName(enter) {
        const name = nameField.text.trim()
        if (name === "") {
            if (enter) {
                nameField.error = qsTr("Enter a name.")
                return
            }
            restoreName()
            return
        }
        nameField.error = ""
        if (name !== account.name) renamed(name)
    }
    // "graduation-cap" reads "Graduation cap"; a version suffix goes ("gamepad-2": "Gamepad").
    function iconLabel(name) {
        const words = name.split("-").filter(w => !/^[0-9]+$/.test(w)).join(" ")
        return words.charAt(0).toUpperCase() + words.slice(1)
    }
    function restoreName() {
        nameField.error = ""
        nameField.text = account.name
    }

    title: account.name
    lede: account.address + " · " + providerName
    back: qsTr("Accounts")
    // The account's mark at 40 px, as the rail's disc: a live view of its color and icon.
    heading: Rectangle {
        objectName: "accountDisc"
        implicitWidth: 40
        implicitHeight: 40
        radius: 20
        color: (root.account.avatar ?? "") !== "" ? "transparent" : Theme.accountColor(root.account.tone)
        Avatar {
            visible: (root.account.avatar ?? "") !== ""
            anchors.fill: parent
            size: 40
            name: root.account.name
            photoSource: root.account.avatar ?? ""
        }
        Icon {
            visible: (root.account.avatar ?? "") === "" && (root.account.iconPath ?? "") !== ""
            anchors.centerIn: parent
            path: root.account.iconPath ?? ""
            size: 20
            stroke: 2
            color: Theme.pageGround
        }
        Label {
            visible: (root.account.avatar ?? "") === "" && (root.account.iconPath ?? "") === ""
            anchors.centerIn: parent
            style: Theme.text.subtitle
            color: Theme.pageGround
            text: root.account.letter ?? root.account.name.charAt(0).toUpperCase()
        }
    }

    SettingGroup {
        title: qsTr("Account")
        SettingCard {
            SettingRow {
                title: qsTr("Name")
                description: qsTr("Hyperbox shows it with the account’s color and icon.")
                TextField {
                    id: nameField
                    Layout.preferredWidth: Theme.px(240)
                    label: qsTr("Account name")
                    hideLabel: true
                    text: root.account.name
                    onTextChanged: if (text.trim() !== "") error = ""
                    // Esc puts the saved name back here, and does not close Settings.
                    Keys.onShortcutOverride: event => event.accepted = event.key === Qt.Key_Escape
                        && (nameField.text !== root.account.name || nameField.error !== "")
                    Keys.onEscapePressed: root.restoreName()
                    Connections {
                        target: nameField.input
                        function onAccepted() { root.commitName(true) }
                        function onActiveFocusChanged() { if (!nameField.input.activeFocus) root.commitName(false) }
                    }
                }
            }
            SettingRow {
                title: qsTr("Color")
                description: qsTr("A color in use shows which account has it. Choosing it swaps the colors.")
                ColorSwatches {
                    id: swatches
                    label: qsTr("Color for %1").arg(root.account.name)
                    value: root.account.tone
                    usedBy: root.usedBy
                    usedMarks: root.usedMarks
                    onChosen: tone => root.colorChosen(tone)
                }
            }
            SettingRow {
                title: qsTr("Icon")
                description: qsTr("Shows in the rail and the sidebar, and in the mail list when the list shows icons or avatars. Fetching a photo sends a hash of your address to Gravatar.")
                note: root.avatarNote
                AccountIconPicker {
                    id: iconPicker
                    tone: root.account.tone
                    icon: root.account.icon ?? ""
                    iconPath: root.account.iconPath ?? ""
                    letter: root.account.letter ?? ""
                    accountName: root.account.name
                    iconLabel: root.iconLabel(root.account.icon ?? "")
                    avatar: root.account.avatar ?? ""
                    savedAvatar: root.account.savedAvatar ?? ""
                    avatarFetching: root.avatarFetching
                    gravatar: root.gravatar
                    search: root.iconSearch
                    onChosen: name => {
                        root.avatarNote = ""
                        root.iconChosen(name)
                    }
                    onPhotoChosen: {
                        root.avatarNote = ""
                        root.avatarUsed()
                    }
                    onPhotoFileChosen: file => {
                        root.avatarNote = ""
                        root.avatarFileChosen(file)
                    }
                    onPhotoFetchRequested: {
                        root.avatarNote = ""
                        root.avatarFetchRequested()
                    }
                    onPhotoRemoved: {
                        root.avatarNote = ""
                        root.avatarCleared()
                    }
                }
            }
            SettingRow {
                visible: !root.calendarOnly && root.mailAccountCount > 1
                title: qsTr("Show in Unified Inbox")
                description: qsTr("When this is off, the account’s mail is not in the all-account mailboxes, their counts or new-mail notifications.")
                Switch {
                    objectName: "accountUnifiedSwitch"
                    text: qsTr("Show %1 in Unified Inbox").arg(root.account.name)
                    hideLabel: true
                    checked: root.account.unified ?? true
                    onToggled: root.unifiedToggled(checked)
                }
            }
            // Where Archive moves mail, for a server that may mark no archive folder (IMAP,
            // JMAP). A chosen folder that left the server turns Archive off until another is chosen.
            SettingRow {
                id: archiveRow
                readonly property var facts: root.archiveFacts
                readonly property bool off: !!facts && (facts.gone || (facts.chosen === null && facts.automatic === ""))
                visible: !root.calendarOnly && root.account.archivePicker === true
                title: qsTr("Archive folder")
                status: off ? "warning" : ""
                description: facts?.gone ? qsTr("%1 is not on the server, so Archive is off. Choose another folder.").arg(facts.chosen.name)
                    : off ? qsTr("Hyperbox found no Archive folder, so Archive is off. Choose the folder Archive moves mail to.")
                    : qsTr("Archive moves mail to this folder. Automatic uses the archive folder that Hyperbox finds on the server.")
                Select {
                    id: archiveSelect
                    objectName: "archiveFolderSelect"
                    Layout.preferredWidth: Theme.px(240)
                    label: qsTr("Archive folder")
                    hideLabel: true
                    enabled: archiveRow.facts !== null
                    placeholder: qsTr("Loading…")
                    options: root.archiveOptions
                    value: archiveRow.facts ? (archiveRow.facts.chosen?.id ?? "") : undefined
                    onActivated: v => { if (v !== value) root.archiveFolderChosen(v) }
                }
            }
        }
    }

    SettingGroup {
        title: qsTr("Sign-in")
        SettingCard {
            SettingRow {
                visible: root.calendarOnly
                title: qsTr("Server")
                description: (root.account.caldavHost || root.account.address)
                    + (root.account.caldavUser ? " · " + root.account.caldavUser : "")
                Button {
                    objectName: "editCaldavAccount"
                    text: qsTr("Edit connection…")
                    onClicked: root.connectCaldavRequested()
                }
            }
            SettingRow {
                visible: root.calendarOnly
                title: qsTr("Calendars")
                description: root.calendars === 1 ? qsTr("1 calendar") : qsTr("%1 calendars").arg(root.calendars)
            }
            SettingRow {
                visible: root.calendarOnly
                title: qsTr("Password")
                status: root.signInExpired ? "danger" : ""
                description: root.signInExpired ? qsTr("The server did not accept the saved password.")
                    : qsTr("Hyperbox keeps it in your system keyring.")
            }
            // IMAP. "Edit" (a new connection test) and "Change password" come with their flows;
            // until then the rows say where the account connects and where its password is.
            SettingRow {
                visible: root.imap && root.fix === ""
                title: qsTr("Server")
                description: root.account.mailHost && root.account.sendHost
                    ? qsTr("Incoming %1 · Outgoing %2").arg(root.account.mailHost).arg(root.account.sendHost)
                    : root.account.server ?? ""
            }
            SettingRow {
                visible: root.imap && root.fix === ""
                title: qsTr("Password")
                status: root.signInExpired ? "danger" : ""
                description: root.signInExpired ? qsTr("The server did not accept the saved password.")
                    : qsTr("Hyperbox keeps it in your system keyring.")
            }
            // Proton Mail Bridge. "Change Bridge password" comes with its flow.
            SettingRow {
                visible: root.proton && root.fix === ""
                title: qsTr("Proton Mail Bridge")
                description: qsTr("Hyperbox keeps the Bridge password in your system keyring. Bridge must run on this computer.")
            }

            // Gmail.
            SettingRow {
                visible: root.google
                title: qsTr("Google account")
                status: root.signInExpired ? "danger" : ""
                description: root.signInExpired ? qsTr("Google ended the sign-in. Mail is paused until you sign in again.")
                    : qsTr("Signed in with Google.")
                Button {
                    id: signIn
                    // A message or the list end can ask for a new sign-in while the account still
                    // syncs, so the button always shows.
                    variant: root.signInExpired ? "primary" : "secondary"
                    icon.name: "google"
                    text: qsTr("Sign in again")
                    loading: root.signingIn
                    loadingLabel: qsTr("Signing in…")
                    onClicked: root.signInAgain()
                }
            }

            // Microsoft. One sign-in opens mail, sending and the calendar, so all of them pause;
            // an account added before the Graph calendar has none.
            SettingRow {
                id: microsoftSignInRow
                visible: root.microsoft && root.fix === ""
                title: qsTr("Microsoft account")
                status: root.signInExpired ? "danger" : ""
                description: !root.signInExpired ? qsTr("Signed in with Microsoft.")
                    : root.account.calendar ? qsTr("Microsoft ended the sign-in. Mail, sending and calendar are paused until you sign in again.")
                    : qsTr("Microsoft ended the sign-in. Mail and sending are paused until you sign in again.")
                Button {
                    id: microsoftSignIn
                    // A message or the list end can ask for a new sign-in while the account still
                    // syncs, so the button always shows.
                    variant: root.signInExpired ? "primary" : "secondary"
                    icon.name: "microsoft"
                    text: qsTr("Sign in again")
                    loading: root.signingIn
                    loadingLabel: qsTr("Signing in…")
                    onClicked: root.signInAgain()
                }
            }

            // Bridge has a new certificate (FixBridgeCert). The new certificate is trusted only
            // by a click; "Do not trust" keeps the block.
            SettingRow {
                visible: root.fix === "bridgeCert"
                title: qsTr("Bridge certificate")
                status: "warning"
                description: root.bridgeFailed ? qsTr("Hyperbox now trusts the new certificate, but Bridge is not running.")
                    : root.declined ? qsTr("You did not trust the new certificate, so %1 stays paused. Trust it here when you know that Bridge made it.").arg(root.account.name)
                    : qsTr("Bridge has a new certificate, so Hyperbox stopped. This is normal after you reinstall or reset Bridge. If you did neither, do not trust it.")

                HelpCard {
                    id: bridgeCard
                    readonly property var was: root.bridgeFacts?.was ?? null
                    readonly property var now: root.bridgeFacts?.now ?? null
                    readonly property bool launcher: root.bridgeFacts?.launcher ?? false
                    function when(c) {
                        return c.validFrom ? qsTr("valid from %1").arg(Format.certificateDate(c.validFrom))
                            : Format.fingerprint(c.fingerprint).split("\n")[0] + "…"
                    }
                    Layout.fillWidth: true
                    Layout.maximumWidth: 440
                    icon: root.bridgeFailed ? "alert" : ""
                    tone: root.bridgeFailed ? "danger" : ""
                    title: root.bridgeFailed ? qsTr("Bridge did not answer") : ""
                    subtitle: root.bridgeFailed ? qsTr("Hyperbox saved the new certificate.") : ""
                    text: root.bridgeFailed ? qsTr("Start Bridge on this computer, then click Try again.") : ""
                    facts: root.bridgeFailed ? [] : [
                        was ? { label: qsTr("Was"), value: when(was), old: true } : null,
                        now ? { label: qsTr("Now"), value: when(now) + " · " + root.account.mailHost } : null
                    ].filter(f => f !== null)
                    details: root.bridgeFailed ? [] : [
                        was ? { label: qsTr("Was"), value: Format.fingerprint(was.fingerprint), mono: true, old: true } : null,
                        now ? { label: qsTr("Now"), value: Format.fingerprint(now.fingerprint), mono: true } : null
                    ].filter(f => f !== null)
                    // "Open Bridge" only when Bridge has a desktop entry here.
                    actions: {
                        const open = launcher ? [{ label: qsTr("Open Bridge"), icon: "external" }] : []
                        if (root.bridgeFailed) return [{ label: qsTr("Try again"), icon: "", primary: true, loadingLabel: qsTr("Checking…") }].concat(open)
                        // Trust waits until the card shows the certificate it trusts.
                        const trust = { label: qsTr("Trust the new certificate"), icon: "", primary: !root.declined, loadingLabel: qsTr("Connecting to Bridge…"),
                                        disabled: now === null, tooltip: now === null ? qsTr("Hyperbox has not read the new certificate yet.") : "" }
                        return [trust].concat(open, root.declined ? [] : [{ label: qsTr("Do not trust"), icon: "", ghost: true }])
                    }
                    busyAction: root.checking ? 0 : -1
                    onActionClicked: index => {
                        const label = actions[index].label
                        if (label === qsTr("Open Bridge")) return root.openBridge()
                        if (root.checking) return
                        if (label === qsTr("Do not trust")) {
                            root.declineCertificate()
                            // The focus stays in the card: on the trust that is still offered.
                            Qt.callLater(() => bridgeCard.actionButton(0)?.forceActiveFocus(Qt.TabFocusReason))
                            return
                        }
                        root.fixStep = "checking"
                        if (root.bridgeFailed) root.retryBlocked()
                        else root.trustCertificate(bridgeCard.now.fingerprint)
                    }
                }
            }

            // The fix, in a Sign-in row.
            SettingRow {
                visible: root.fix !== "" && root.fix !== "bridgeCert"
                title: qsTr("Sign-in")
                status: "danger"
                description: root.fix === "outlookImap"
                    ? (root.signInWaiting ? qsTr("Microsoft’s sign-in page is open in your browser. Sign in there, then come back here.")
                        : qsTr("%1 signed you in but did not let Hyperbox read mail. The usual cause: IMAP is off in Outlook settings.").arg(root.providerName))
                    : root.fix === "fastmailPlan"
                    ? (root.account.calendar ? qsTr("Fastmail did not accept the app password. Mail, sending and calendar are paused.")
                        : qsTr("Fastmail did not accept the app password. Mail and sending are paused."))
                    : root.account.calendar && !root.blocked.calendar
                    ? qsTr("Hyperbox needs a new approval to read mail. The calendar still syncs.")
                    : qsTr("Hyperbox needs a new approval to read mail.")

                HelpCard {
                    id: fixCard
                    readonly property bool refused: root.fixStep === "refused"
                    readonly property bool waiting: root.fix === "outlookImap" && root.signInWaiting
                    readonly property bool passwordOpen: root.fix === "fastmailPlan" && root.fixStep !== ""
                    Layout.fillWidth: true
                    Layout.maximumWidth: 440
                    icon: refused && root.fix !== "fastmailPlan" ? "alert" : ""
                    tone: refused && root.fix !== "fastmailPlan" ? "danger" : ""
                    title: root.fix === "outlookImap" ? (refused ? qsTr("IMAP is still off") : qsTr("Turn on IMAP in Outlook settings"))
                        : root.fix === "fastmailPlan" ? qsTr("Your plan may not allow mail apps")
                        : refused ? qsTr("Not approved yet") : qsTr("Approve Hyperbox again")
                    subtitle: !refused ? ""
                        : root.fix === "outlookImap" ? qsTr("Outlook can take a few minutes to turn it on. Wait, then sign in again.")
                        : root.fix === "adminConsent" ? qsTr("Checked at %1.").arg(root.checkedAt) : ""
                    headAction: root.fix === "outlookImap" && root.account.help?.settings ? qsTr("Open Outlook settings")
                        : root.fix === "fastmailPlan" && root.account.help?.plans ? qsTr("Open Fastmail plans") : ""
                    text: root.fix === "fastmailPlan"
                        ? qsTr("Fastmail Basic does not allow mail apps. If your plan is Basic, change to Standard or Professional. If not, make a new app password.")
                        : root.fix === "adminConsent"
                        ? (refused ? qsTr("Sign in again and approve Hyperbox, or ask your admin to open the link. Then click Try again.")
                            : qsTr("Sign in again and approve Hyperbox. If your organization lets only an admin approve apps, send this link to your IT admin, then click Try again."))
                        : ""
                    steps: root.fix !== "outlookImap" ? [] : [
                        [qsTr("In Outlook on the web, open "), { path: qsTr("Settings › Mail › Forwarding and IMAP") }, "."],
                        [qsTr("Turn on "), { strong: qsTr("Let devices and apps use IMAP") }, qsTr(", then click Save.")],
                        qsTr("Come back here and click Sign in again.")
                    ]
                    // Depends only on the card's shape: a new list makes new buttons.
                    actions: root.fix === "outlookImap"
                        ? (waiting ? [{ label: qsTr("Open the browser again"), icon: "external" }, { label: qsTr("Cancel"), icon: "", ghost: true }]
                            : [{ label: qsTr("Sign in again"), icon: "microsoft", primary: true, loadingLabel: qsTr("Signing in…") }])
                        : root.fix === "fastmailPlan"
                        ? (passwordOpen ? [{ label: qsTr("Sign in"), icon: "", primary: true, loadingLabel: qsTr("Signing in…") },
                                           { label: qsTr("Cancel"), icon: "", ghost: true }]
                            : [{ label: qsTr("Sign in again"), icon: "", primary: true }])
                        : [{ label: qsTr("Try again"), icon: "", primary: true, loadingLabel: qsTr("Checking…") },
                           { label: qsTr("Sign in again"), icon: "microsoft", loadingLabel: qsTr("Signing in…") }]
                    busyAction: root.fix === "adminConsent" ? (root.checking ? 0 : root.signingIn ? 1 : -1)
                        : root.checking || (root.signingIn && !waiting) ? 0 : -1
                    onHeadActionClicked: root.openUrl(root.fix === "outlookImap" ? root.account.help.settings : root.account.help.plans)
                    onActionClicked: index => {
                        if (root.fix === "outlookImap") {
                            if (!waiting) root.signInAgain()
                            else if (index === 0) root.openUrl(root.signInUrl)
                            else root.cancelSignIn()
                        } else if (root.fix === "fastmailPlan") {
                            // Later: the new shape replaces the button that sends this signal.
                            if (!passwordOpen) Qt.callLater(root.openPassword)
                            else if (index === 0) root.submitPassword()
                            else Qt.callLater(root.closePassword)
                        } else if (index === 0) {
                            if (root.checking) return
                            root.fixStep = "checking"
                            root.retryBlocked()
                        } else {
                            root.signInAgain()
                        }
                    }

                    // FixAdminConsent: the approval page for the admin.
                    CopyField {
                        id: approvalLink
                        visible: root.fix === "adminConsent" && value !== ""
                        Layout.fillWidth: true
                        label: qsTr("Approval link for your admin")
                        value: Object.values(root.blocked).map(b => b.help).find(h => h) ?? ""
                        hint: qsTr("Hyperbox asks to read and send your mail and to read and change your calendars. Nothing else.")
                    }
                    // FixFastmailPlan: a new app password, in the card (owner, 2026-11-19: no dialog).
                    TextField {
                        id: passwordField
                        visible: fixCard.passwordOpen
                        Layout.fillWidth: true
                        label: qsTr("App password")
                        echoMode: TextInput.Password
                        readOnly: root.checking
                        hint: qsTr("Paste a new app password from Fastmail, with access to Mail, Contacts & Calendars.")
                        error: root.fixStep === "refused" ? qsTr("Fastmail did not accept it. Check your plan, or make a new app password.")
                            : root.fixStep === "offline" ? qsTr("Hyperbox could not reach Fastmail. Check your connection, then try again.")
                            : root.fixStep === "failed" ? qsTr("Fastmail could not sync. Try again later.") : ""
                        onTextChanged: if (root.fixStep !== "checking" && root.fixStep !== "password" && fixCard.passwordOpen) root.fixStep = "password"
                        Connections {
                            target: passwordField.input
                            function onAccepted() { root.submitPassword() }
                        }
                        Keys.onShortcutOverride: event => event.accepted = event.key === Qt.Key_Escape && !root.checking
                        Keys.onEscapePressed: root.closePassword()
                    }
                    // FixOutlookImap waiting: the browser has Microsoft's page.
                    RowLayout {
                        visible: fixCard.waiting
                        spacing: 10
                        Spinner {
                            size: 14
                            decorative: true
                        }
                        Label {
                            style: Theme.text.caption
                            color: Theme.fgMuted
                            text: qsTr("Waiting for Microsoft…")
                        }
                    }
                }
            }

            // ADR 0016 D4: only the paused services say so. Proton shows the row always: its calendar is
            // not shared with mail apps (AccountProvider proton).
            SettingRow {
                visible: root.fix !== "" || root.proton || root.graphSend
                title: qsTr("Services")
                description: qsTr("What this account syncs.")
                ServiceList {
                    id: services
                    services: {
                        const paused = root.fix === "fastmailPlan" ? qsTr("paused until you sign in")
                            : root.fix === "outlookImap" ? qsTr("paused: IMAP is off in Outlook")
                            : root.bridgeFailed ? qsTr("paused: Bridge is not running")
                            : root.fix === "bridgeCert" && root.declined ? qsTr("paused: certificate not trusted")
                            : root.fix === "bridgeCert" ? qsTr("paused: Bridge certificate changed")
                            : qsTr("paused until Hyperbox is approved")
                        if (root.proton) {
                            const bridge = (host, port) => qsTr("Bridge · %1:%2").arg(host).arg(port)
                            const off = root.fix === "bridgeCert"
                            return [
                                off ? { name: qsTr("Mail"), state: "paused", detail: paused } : { name: qsTr("Mail"), detail: bridge(root.account.mailHost, root.account.mailPort) },
                                off ? { name: qsTr("Sending"), state: "paused", detail: paused } : { name: qsTr("Sending"), detail: bridge(root.account.sendHost, root.account.sendPort) },
                                { name: qsTr("Calendar"), state: "info", detail: qsTr("Proton does not share its calendar with mail apps") }
                            ]
                        }
                        const off = { mail: root.fix !== "adminConsent" ? root.fix !== "" : root.blocked.mail !== undefined,
                                      submit: root.fix === "fastmailPlan" || root.blocked.submit !== undefined,
                                      calendar: root.fix === "fastmailPlan" || root.blocked.calendar !== undefined }
                        const row = (name, key, detail) => off[key] ? { name: name, state: "paused", detail: paused } : { name: name, detail: detail }
                        const sending = root.graphSend && !off.submit
                            ? { name: qsTr("Sending"), state: "info", detail: qsTr("through Microsoft: your organization turned off SMTP") }
                            : row(qsTr("Sending"), "submit", root.account.sendHost ?? "")
                        const list = [row(qsTr("Mail"), "mail", root.account.mailHost ?? ""), sending]
                        if (root.account.calendar)
                            list.push(row(qsTr("Calendar"), "calendar", root.calendars === 1 ? qsTr("1 calendar") : qsTr("%1 calendars").arg(root.calendars)))
                        return list
                    }
                }
            }
        }
    }

    SettingGroup {
        visible: !root.calendarOnly && !root.google && !root.microsoft
        title: qsTr("Calendar")
        SettingCard {
            SettingRow {
                title: qsTr("CalDAV calendar")
                description: root.account.calendar && (root.account.caldavHost ?? "") !== ""
                    ? (root.account.caldavUser ? root.account.caldavHost + " · " + root.account.caldavUser : root.account.caldavHost)
                    : root.account.calendar
                    ? (root.calendars === 1 ? qsTr("1 calendar") : qsTr("%1 calendars").arg(root.calendars))
                    : qsTr("Connect Radicale, Nextcloud or another CalDAV calendar server.")
                Button {
                    objectName: "connectAccountCaldav"
                    visible: !root.account.calendar
                    text: qsTr("Connect…")
                    onClicked: root.connectCaldavRequested()
                }
                RowLayout {
                    visible: !!root.account.calendar && (root.account.caldavHost ?? "") !== ""
                    spacing: 8
                    Button {
                        objectName: "editAccountCaldav"
                        text: qsTr("Edit…")
                        onClicked: root.connectCaldavRequested()
                    }
                    Button {
                        objectName: "disconnectAccountCaldav"
                        variant: "danger"
                        text: qsTr("Disconnect")
                        onClicked: root.disconnectCalendarRequested()
                    }
                }
            }
        }
    }

    // The account's own choice lives in Settings › Notifications.
    AccountSending {
        id: sending
        visible: !root.calendarOnly
        account: root.account
        providerName: root.providerName
        importing: root.importing
        onSenderNameSaved: name => root.senderNameSaved(name)
        onIdentitySaved: (address, name) => root.identitySaved(address, name)
        onIdentityRemoved: address => root.identityRemoved(address)
        onSignatureSwitchesSaved: (address, forReplies, aboveQuote) => root.signatureSwitchesSaved(address, forReplies, aboveQuote)
        onSignatureRemoved: address => root.signatureRemoved(address)
        onSignatureWindowRequested: (address, name) => root.signatureWindowRequested(address, name)
        onImportClicked: root.importClicked()
    }

    SettingGroup {
        visible: !root.calendarOnly
        title: qsTr("Notifications")
        SettingCard {
            SettingRow {
                objectName: "accountNotifications"
                title: qsTr("New mail")
                description: root.notifyText
                clickable: true
                onClicked: root.openNotifications()
            }
        }
    }

    SettingGroup {
        title: qsTr("Remove")
        SettingCard {
            SettingRow {
                title: qsTr("Remove from this computer")
                description: root.calendarOnly ? qsTr("The events stay on the server.") : qsTr("The mail stays on the server.")
                Button {
                    id: remove
                    variant: "danger"
                    text: qsTr("Remove account")
                    onClicked: root.removeClicked()
                }
            }
        }
    }
}
