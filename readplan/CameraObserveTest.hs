module Main (main) where

import Control.Exception (bracket)
import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.List (isInfixOf)
import Data.Word (Word32)
import System.Directory (createDirectory, removePathForcibly)
import System.Environment (getArgs, getEnv)
import System.Exit (ExitCode(..))
import System.FilePath ((</>))
import System.Posix.Temp (mkdtemp)
import System.Process (readProcessWithExitCode)
import Text.Printf (printf)

wordsLE :: [Word32] -> B.ByteString
wordsLE = B.pack . concatMap (\w -> [fromIntegral (w `shiftR` n) | n <- [0,8,16,24]])

capture :: FilePath -> IO FilePath
capture path = createDirectory path >> createDirectory (path </> "ram") >> pure path

window :: FilePath -> Int -> Int -> B.ByteString -> IO ()
window dir pass addr = B.writeFile (dir </> "ram" </> printf "%03d-%08x.bin" pass addr)

header :: Word32 -> B.ByteString
header next = B.replicate 28 0 <> wordsLE [8188 + 65536*next]

consoleCapture :: FilePath -> Word32 -> Word32 -> IO FilePath
consoleCapture path next tick = do
  dir <- capture path
  window dir 0 0x400a0800 (header next)
  window dir 0 0x400c0800 (wordsLE [tick])
  window dir 0 0x000c0800 (wordsLE [tick+1])
  window dir 0 0x40a5b5e0 (B.pack [0,1,1])
  window dir 0 0x4004f25c (wordsLE [1])
  window dir 0 0x4089ea94 (wordsLE [0x00726478])
  window dir 0 0x400c07e4 (B.replicate 16 0)
  pure dir

fixtures :: FilePath -> FilePath -> IO ()
fixtures binary root = do
  let expect args accepted fragment = do
        (status, out, err) <- readProcessWithExitCode binary args ""
        unless ((status == ExitSuccess) == accepted && fragment `isInfixOf` (out ++ err)) $
          fail (show (args, status, out, err))
  heap <- capture (root </> "heap")
  let sample p brk current peak = do
        window heap p 0x829a08 (wordsLE [brk])
        window heap p 0x9adda8 (wordsLE [current])
        window heap p 0x9addd0 (wordsLE [peak,peak])
  sample 0 0xa90000 0x1e600 0x20000
  sample 1 0xa8f000 0x1d600 0x20000
  expect ["heap",heap,"2"] True "pass=1 backing_bytes=120320 boot_max_backing_bytes=131072"
  sample 1 0xa8f000 0x1d600 0x1f000
  expect ["heap",heap,"2"] False "peak decreased"
  sample 1 0xa8f000 0x1d604 0x20000
  expect ["heap",heap,"2"] False "inconsistent break/arena"

  mapping <- capture (root </> "map")
  let chosen = 43 :: Int
      taskAddress base tid = base + 40*(tid-1) + 16
      descriptor = wordsLE [256,0x00a10200,0,0,43,1]
  mapM_ (\tid -> do
    window mapping 0 (taskAddress 0x4005beac tid) (if tid == chosen then descriptor else B.replicate 24 0)
    window mapping 0 (taskAddress 0x400ebe6c tid) (B.replicate 24 0)) [1,2,3,4,7,33,35,36,43,55,56,62,64,72,73,80]
  stacks <- capture (root </> "stacks")
  window stacks 0 (taskAddress 0x4005beac chosen) descriptor
  window stacks 0 (taskAddress 0x0005beac chosen) descriptor
  window stacks 0 0x00a10200 (B.replicate 246 43 <> B.pack [0,43])
  window stacks 0 0x00a102f8 (B.replicate 8 0)
  expect ["stacks",mapping,stacks] True "task=43 domain=A arena_bytes=256 painted_prefix_bytes=246 touched_depth_lower_bound_bytes=10"
  window stacks 0 (taskAddress 0x0005beac chosen) (wordsLE [256,0x00a10300,0,0,43,1])
  expect ["stacks",mapping,stacks] False "descriptor changed"

  before <- consoleCapture (root </> "before") 5 100
  after <- consoleCapture (root </> "after") 7 120
  logs <- capture (root </> "log")
  window logs 0 0x400a0800 (header 7)
  window logs 0 0x000a0800 (header 8)
  window logs 0 0x400c07e4 (B.replicate 16 0)
  let messages resultTick = wordsLE [15,0x3b0d032b,0,102,15,0x13a52b03,0,resultTick]
  window logs 0 0x400a0884 (messages 111)
  expect ["console",before,after,logs] True "one ordered request/result send pair"
  window logs 0 0x400a0884 (messages 101)
  expect ["console",before,after,logs] True "no unique ordered AF request/result pair"
  window logs 0 0x400a0884 (messages 122)
  expect ["console",before,after,logs] False "outside the bracket"
  window logs 0 0x000a0800 (header 1)
  expect ["console",before,after,logs] False "cursor wrapped or reset"
  window logs 0 0x000a0800 (header 8)
  window logs 0 0x400c07e4 (wordsLE [15,0,0,0])
  expect ["console",before,after,logs] False "last console slot is not pristine"

main :: IO ()
main = do
  args <- getArgs
  case args of
    [binary] -> do
      parent <- getEnv "TEST_TMPDIR"
      bracket (mkdtemp (parent </> "camera-observe.XXXXXX")) removePathForcibly (fixtures binary)
    _ -> fail "expected camera-observe executable"
