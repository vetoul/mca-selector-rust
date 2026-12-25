// Compile only the built-in adapter here. The optional build step needs
// its class file. A source-mode launch calls main with the operation name.
def config = new org.codehaus.groovy.control.CompilerConfiguration()
// Groovy bundled with MCA Selector 2.9 cannot decode JDK 25 class
// files. Ask the running JVM to resolve types in this fixed source.
config.optimizationOptions.asmResolving = false
if (args.size() == 1) config.setTargetDirectory('classes')
def bridge = new GroovyClassLoader(this.class.classLoader, config).parseClass(args[0], 'bridge.groovy')
if (args.size() == 2) bridge.main(args.tail())
