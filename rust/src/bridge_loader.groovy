// Compile only the built-in adapter here. The optional build step needs
// its class file. A source-mode launch calls main with the operation name.
def config = new org.codehaus.groovy.control.CompilerConfiguration()
// Groovy bundled with MCA Selector 2.9 cannot decode JDK 25 class
// files. Ask the running JVM to resolve types in this fixed source.
config.optimizationOptions.asmResolving = false
// Resolve Java I/O types with the same configuration as the adapter.
binding.setVariable('config', config)
new GroovyShell(binding, config).evaluate('''
String source
if (args.length == 0) {
    config.setTargetDirectory('classes')
    source = new File('bridge.groovy').getText('UTF-8')
} else {
    // Rust sends just the built-in adapter before the process handshake.
    def input = new DataInputStream(System.in)
    byte[] bytes = new byte[input.readInt()]
    input.readFully(bytes)
    source = new String(bytes, 'UTF-8')
}
def bridge = new GroovyClassLoader(this.class.classLoader, config).parseClass(source, 'bridge.groovy')
if (args.length != 0) bridge.main(args)
''')
