// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

// A TLS 1.3 server from the Go standard library that offers only the group
// X25519MLKEM768. Test tool: it is never part of a product.
//
//	go run server.go ROOT.pem PORT.txt
//
// It writes its root certificate and its port to the two files, serves one
// connection, and sends every line back reversed, as `openssl s_server -rev`
// does.

// A program outside a module gets the settings of old Go versions, which leave
// out the post-quantum group.
//go:debug tlsmlkem=1

package main

import (
	"bufio"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"fmt"
	"io"
	"log"
	"math/big"
	"net"
	"os"
	"runtime"
	"slices"
	"time"
)

func must[T any](value T, err error) T {
	if err != nil {
		log.Fatal(err)
	}
	return value
}

func certificates() (root []byte, leaf tls.Certificate) {
	now := time.Now()
	rootKey := must(ecdsa.GenerateKey(elliptic.P256(), rand.Reader))
	rootTemplate := &x509.Certificate{
		SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "Interop Test Root"},
		NotBefore: now.Add(-time.Hour), NotAfter: now.Add(24 * time.Hour),
		IsCA: true, BasicConstraintsValid: true, KeyUsage: x509.KeyUsageCertSign,
	}
	root = must(x509.CreateCertificate(rand.Reader, rootTemplate, rootTemplate, rootKey.Public(), rootKey))
	leafKey := must(ecdsa.GenerateKey(elliptic.P256(), rand.Reader))
	leafTemplate := &x509.Certificate{
		SerialNumber: big.NewInt(2), Subject: pkix.Name{CommonName: "localhost"}, DNSNames: []string{"localhost"},
		NotBefore: now.Add(-time.Hour), NotAfter: now.Add(24 * time.Hour),
		KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	der := must(x509.CreateCertificate(rand.Reader, leafTemplate, rootTemplate, leafKey.Public(), rootKey))
	return root, tls.Certificate{Certificate: [][]byte{der}, PrivateKey: leafKey}
}

func main() {
	if len(os.Args) != 3 {
		log.Fatal("usage: server ROOT.pem PORT.txt")
	}
	root, leaf := certificates()
	config := &tls.Config{
		MinVersion: tls.VersionTLS13, Certificates: []tls.Certificate{leaf},
		CurvePreferences: []tls.CurveID{tls.X25519MLKEM768},
	}
	listener := must(net.Listen("tcp", "127.0.0.1:0"))
	block := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: root})
	must(0, os.WriteFile(os.Args[1], block, 0o600))
	must(0, os.WriteFile(os.Args[2]+".new", fmt.Appendln(nil, listener.Addr().(*net.TCPAddr).Port), 0o600))
	must(0, os.Rename(os.Args[2]+".new", os.Args[2])) // appears complete

	conn := tls.Server(must(listener.Accept()), config)
	must(0, conn.SetDeadline(time.Now().Add(time.Minute)))
	must(0, conn.Handshake())
	fmt.Printf("%s server: handshake complete, %s\n", runtime.Version(), tls.CipherSuiteName(conn.ConnectionState().CipherSuite))
	lines := bufio.NewReader(conn)
	for {
		line, err := lines.ReadBytes('\n')
		if err == io.EOF {
			break
		}
		must(line, err)
		slices.Reverse(line[:len(line)-1])
		must(conn.Write(line))
	}
	must(0, conn.Close())
}
