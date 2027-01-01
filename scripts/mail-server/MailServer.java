import com.icegreen.greenmail.util.GreenMail;
import com.icegreen.greenmail.util.ServerSetup;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

// Only GreenMail's in-memory mailbox services. No standalone admin server or relay.
class MailServer {
    private static final String LOOPBACK = "127.0.0.1";

    public static void main(String[] args) throws Exception {
        System.setProperty("greenmail.tls.keystore.file", Path.of("server.p12").toAbsolutePath().toString());
        System.setProperty("greenmail.tls.keystore.password", Files.readString(Path.of("store-password")));
        var mail = new GreenMail(new ServerSetup[] {
            new ServerSetup(0, LOOPBACK, ServerSetup.PROTOCOL_SMTPS),
            new ServerSetup(0, LOOPBACK, ServerSetup.PROTOCOL_IMAPS),
            new ServerSetup(0, LOOPBACK, ServerSetup.PROTOCOL_POP3S)
        });
        var users = Files.readAllLines(Path.of("users"));
        var sender = mail.setUser(users.get(0), users.get(0), users.get(1));
        var recipient = mail.setUser(users.get(2), users.get(2), users.get(3));
        var copy = mail.setUser(users.get(4), users.get(4), users.get(5));
        var blind = mail.setUser(users.get(6), users.get(6), users.get(7));
        var forward = mail.setUser(users.get(8), users.get(8), users.get(9));
        var shared = Files.readAllLines(Path.of("shared"));
        var origin = mail.setUser(shared.get(0), shared.get(0), shared.get(1));
        var primary = mail.setUser(shared.get(2), shared.get(2), shared.get(3));
        var secondary = mail.setUser(shared.get(4), shared.get(4), shared.get(5));
        var individual = Files.readAllLines(Path.of("individual"));
        var organizer = mail.setUser(individual.get(0), individual.get(0), individual.get(1));
        var guestA = mail.setUser(individual.get(2), individual.get(2), individual.get(3));
        var guestB = mail.setUser(individual.get(4), individual.get(4), individual.get(5));
        try {
            var folders = mail.getManagers().getImapHostManager();
            var archive = folders.createMailbox(sender, "Archive");
            mail.start();
            var ports = new StringBuilder();
            for (var service : List.of(mail.getSmtps(), mail.getImaps(), mail.getPop3s())) {
                if (!LOOPBACK.equals(service.getBindTo()) || service.getPort() <= 0) {
                    throw new IllegalStateException("Invalid listener");
                }
                ports.append(service.getPort()).append('\n');
            }
            Files.writeString(Path.of("ports.tmp"), ports);
            Files.move(Path.of("ports.tmp"), Path.of("ports"));
            System.in.read(); // EOF also stops the server if the runner exits unexpectedly.
            // Only the sender had an Archive folder on first login.
            var filed = folders.getFolder(recipient, "Archive");
            // Count messages independently of the client's Message-ID deduplication.
            if (folders.getInbox(sender).getMessageCount() != 2
                    || folders.getInbox(recipient).getMessageCount() != 0
                    || filed == null || filed.getMessageCount() != 2
                    || archive.getMessageCount() != 0
                    || folders.getInbox(copy).getMessageCount() != 2
                    || folders.getInbox(blind).getMessageCount() != 1
                    || folders.getInbox(forward).getMessageCount() != 2) {
                throw new IllegalStateException("Unexpected mailbox counts after SMTP recovery");
            }
            // Two replies to the sender. Each recipient gets the original
            // and the other recipient's reply, even after repeated syncs.
            for (var user : List.of(origin, primary, secondary)) {
                if (folders.getInbox(user).getMessageCount() != 2) {
                    throw new IllegalStateException("Unexpected delivery count in shared conversation");
                }
            }
            if (folders.getInbox(organizer).getMessageCount() != 0
                    || folders.getInbox(guestA).getMessageCount() != 1
                    || folders.getInbox(guestB).getMessageCount() != 1) {
                throw new IllegalStateException("Unexpected delivery count for individual invitations");
            }
            int invitations = 0;
            int approvals = 0;
            for (var message : mail.getReceivedMessages()) {
                if ("Studio invitation".equals(message.getSubject())) {
                    invitations++;
                    if (message.getAllRecipients().length != 1) {
                        throw new IllegalStateException("A separate invitation had more than one recipient");
                    }
                }
                if ("Final print approval".equals(message.getSubject())) {
                    approvals++;
                }
                if (message.getHeader("Bcc") != null) {
                    throw new IllegalStateException("Delivered message contains a Bcc header");
                }
            }
            if (invitations != 2) {
                throw new IllegalStateException("Expected two separate SMTP messages");
            }
            if (approvals != 1) {
                throw new IllegalStateException("Expected exactly one approval after SMTP recovery");
            }
        } finally {
            mail.stop();
        }
    }
}
