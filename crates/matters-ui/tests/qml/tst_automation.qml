import QtQuick
import QtTest
import matters

// Agents and tools (#200), as a person uses them: from Preferences to the
// page, what a new install allows, allowing a client with the keyboard and
// seeing its token once, changing what it may do, revoking it, giving it a
// new token and removing it. The clients are kept in the database the test files share,
// so each test revokes what it allowed.
Item {
    width: 960
    height: 680

    MainView {
        id: view
        anchors.fill: parent
    }

    TestCase {
        id: testCase
        name: "Automation"
        when: windowShown

        readonly property var controller: view.appController

        function child(name) {
            return findChild(view, name);
        }

        // A control inside dialog `d`, Repeater delegates included.
        function within(d, name) {
            return findChild(d.contentItem, name);
        }

        function clients() {
            return JSON.parse(controller.automationClientsJson());
        }

        function client(name) {
            return clients().find(c => c.name === name);
        }

        function openPage() {
            const prefs = child("preferencesDialog");
            prefs.open();
            tryVerify(() => prefs.opened, 2000, "Preferences opens");
            mouseClick(findChild(prefs, "automationButton"));
            const page = child("automationDialog");
            tryVerify(() => page.opened, 2000, "Agents and Tools opens");
            tryVerify(() => !prefs.visible, 2000, "in place of Preferences");
            return page;
        }

        function type(text) {
            for (const c of text)
                keyClick(c);
        }

        function cleanup() {
            for (const name of ["automationTokenDialog", "automationDialog", "preferencesDialog"]) {
                const p = child(name);
                if (p.visible)
                    p.close();
            }
            for (const c of clients()) {
                if (c.builtIn)
                    continue;
                if (c.allowed)
                    controller.revokeAutomationClient(c.id);
                controller.removeAutomationClient(c.id);
            }
            compare(clients().filter(c => !c.builtIn).length, 0, "the test's clients are gone");
        }

        function test_a_new_install_lets_only_links_add() {
            const page = openPage();
            const links = client("Links");
            compare(links.permissions, ["Create"]);
            compare(links.allowed, true);
            // Links is never offered Trash or Areas.
            compare(links.offers, ["Read", "Create", "Organise"]);
            compare(within(page, "automationPermission-links-Trash"), null);
            compare(within(page, "automationPermission-links-Areas"), null);
            verify(within(page, "automationPermission-links-Create").checked);
            // It has no token to reset or revoke.
            verify(!within(page, "automationReset-links").visible);
            // The command line is listed, not allowed.
            const cli = client("Command line");
            compare(cli.allowed, false);
            compare(within(page, "automationReset-command-line").text, "Allow");
            verify(!within(page, "automationRevoke-command-line").visible);
            compare(clients().filter(c => !c.builtIn && c.allowed).length, 0, "no agent is allowed");
        }

        function test_allowing_a_client_shows_its_token_once_and_revoking_refuses_it() {
            const page = openPage();
            const field = within(page, "automationNewName");
            tryVerify(() => field.activeFocus, 2000, "the keyboard starts in the new client's name");
            compare(within(page, "automationAllow").enabled, false, "nothing to allow without a name");
            type("Planner");
            keyClick(Qt.Key_Return);

            const shown = child("automationTokenDialog");
            tryVerify(() => shown.opened, 2000, "its token is shown");
            const tokenField = within(shown, "automationToken");
            verify(/^matters1_[0-9a-f]{64}$/.test(tokenField.text), tokenField.text);
            tryVerify(() => tokenField.activeFocus, 2000, "the keyboard is on the token, to copy it");
            const first = tokenField.text;
            shown.close();
            tryVerify(() => !shown.visible, 2000, "it closes");
            compare(shown.token, "", "and Matters no longer holds it");
            tryVerify(() => field.activeFocus, 2000, "back on the page");

            let planner = client("Planner");
            compare(planner.permissions, ["Read"], "a new client starts with Read only");
            compare(planner.allowed, true);

            // What it may do changes as its boxes are ticked.
            const create = within(page, "automationPermission-" + planner.id + "-Create");
            verify(create !== null);
            compare(create.Accessible.name, "Planner: Create");
            mouseClick(create);
            tryVerify(() => client("Planner").permissions.includes("Create"), 2000, "Create is given");
            mouseClick(within(page, "automationPermission-" + planner.id + "-Read"));
            tryVerify(() => !client("Planner").permissions.includes("Read"), 2000, "Read is taken away");

            // Revoked, then allowed again with a new token.
            mouseClick(within(page, "automationRevoke-" + planner.id));
            tryVerify(() => !client("Planner").allowed, 2000, "it is revoked");
            const reset = within(page, "automationReset-" + planner.id);
            compare(reset.text, "Allow");
            mouseClick(reset);
            tryVerify(() => shown.opened, 2000, "a new token is shown");
            verify(within(shown, "automationToken").text !== first, "a new one");
            shown.close();
            tryVerify(() => client("Planner").allowed, 2000, "allowed again");

            // Removed once revoked.
            verify(!within(page, "automationRemove-" + planner.id).visible, "not while allowed");
            mouseClick(within(page, "automationRevoke-" + planner.id));
            tryVerify(() => !client("Planner").allowed, 2000, "revoked");
            mouseClick(within(page, "automationRemove-" + planner.id));
            tryVerify(() => client("Planner") === undefined, 2000, "and removed");
        }
    }
}
