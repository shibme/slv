# 🚀 SLV - Secure Local Vault

Securely store, share, and access secrets alongside your codebase with modern encryption techniques.

## 📚 **[Get Started at slv.sh →](https://slv.sh)**
**Complete installation instructions, usage examples, configuration guides, and advanced features.**

---

## 🎯 What is SLV?

SLV (Secure Local Vault) is a free and open-source tool that revolutionizes secret management by:

- **🔐 Encrypting every secret in the file itself** using industry-standard cryptography, so it stays encrypted wherever the file goes
- **📁 Storing secrets directly in your codebase** without exposing sensitive data
- **👥 Enabling secure team collaboration** through key-wrapping and envelope encryption techniques
- **🚀 Integrating seamlessly** with CI/CD pipelines and development workflows
- **☁️ Supporting multiple backends** including AWS KMS, Azure Key Vault, and Google Cloud KMS

## ✨ Key Features

- **Write without access** - Add a secret to a vault that you can't read. Your repository decides who may save the change
- **Post-quantum by default** - New environments and vaults use hybrid X25519 + ML-KEM-1024; opt out with `--ecc`
- **Zero-configuration setup** - Get started in minutes
- **Cross-platform support** - Works on macOS, Linux, and Windows
- **Multiple backends** - Local keyring, cloud KMS services
- **CI/CD integration** - GitHub Actions, Jenkins, and more
- **Environment variable injection** - Seamless integration with existing workflows
- **Git-friendly** - Encrypted vault files can be safely committed
- **Three ways to use it** - Commands, a terminal interface (`slv tui`), and a web interface that only your computer can open (`slv web`)
- **Team collaboration** - Share secrets securely across team members

## 🤝 Contributing

We welcome contributions! Please see our [contributing guidelines](https://slv.sh/docs/#contribute) for details.

1. Fork the repository
2. Create your feature branch (`git checkout -b feature/amazing-feature`)
3. Commit your changes (`git commit -m 'Add some amazing feature'`)
4. Push to the branch (`git push origin feature/amazing-feature`)
5. Open a Pull Request

## 📄 License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.

## 🔗 Links

- **Documentation**: [https://slv.sh](https://slv.sh)
- **GitHub**: [Source code](../../)
- **Issues**: [Report a bug or request a feature](../../issues)
- **Releases**: [Downloads and release notes](../../releases)

---

<p align="center">
  <i>Treat your secrets like your code. 🔐</i>
</p>