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
        mail.setUser(users.get(0), users.get(0), users.get(1));
        mail.setUser(users.get(2), users.get(2), users.get(3));
        try {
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
            // Check the raw mailbox count before a client can deduplicate by Message-ID.
            if (mail.getReceivedMessages().length != 2) {
                throw new IllegalStateException("Expected one submission and one reply");
            }
        } finally {
            mail.stop();
        }
    }
}
