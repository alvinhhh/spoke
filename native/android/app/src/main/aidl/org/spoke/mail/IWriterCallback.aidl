package org.spoke.mail;

// A single complete answer or an error with no model or message text.
oneway interface IWriterCallback {
    void complete(String text);
    void failed();
}
