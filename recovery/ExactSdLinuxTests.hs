module Main (main) where

import Control.Concurrent (forkIO, myThreadId, threadDelay, throwTo)
import Control.Exception (AsyncException(UserInterrupt), IOException, try)
import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.IORef (atomicModifyIORef', newIORef)
import ExactSdLinuxPolicy (LinuxFacts(..), checkIdleDisk)
import ExactSdMedium (DeviceNumber(..), PartitionIdentity(..))
import ExactSdSupervisor (DeadlineMicros(..), supervise)
import GHC.Clock (getMonotonicTimeNSec)
import System.Environment (getEnv)
import System.FilePath ((</>))
import System.IO.Error (mkIOError, permissionErrorType)

check :: String -> Bool -> IO ()
check label condition = unless condition (fail label)

refuses :: String -> IO a -> IO ()
refuses label action = do
  result <- try (action >> pure ()) :: IO (Either IOException ())
  case result of Left _ -> pure (); Right () -> fail (label ++ " unexpectedly passed")

sys, child, childIndex, childDev, childHolders, diskHolders :: FilePath
sys = "/fixture/sdx"
child = sys </> "sdx1"
childIndex = child </> "partition"
childDev = child </> "dev"
childHolders = child </> "holders"
diskHolders = sys </> "holders"

disk, part :: DeviceNumber
disk = DeviceNumber 8 32
part = DeviceNumber 8 33

mounts, swaps :: FilePath
mounts = "/proc/self/mountinfo"
swaps = "/proc/swaps"

header :: String
header = "Filename Type Size Used Priority\n"

facts :: LinuxFacts
facts = LinuxFacts entries contents swapDevice
  where
    entries path
      | path == sys = pure ["queue", "holders", "sdx1"]
      | path `elem` [childHolders, diskHolders] = pure []
      | otherwise = fail "unexpected synthetic directory"
    contents path
      | path == sys </> "dev" = pure "8:32\n"
      | path == childIndex = pure "1\n"
      | path == childDev = pure "8:33\n"
      | path == mounts = pure "1 0 253:0 / / rw - ext4 /dev/other rw\n"
      | path == swaps = pure header
      | otherwise = fail "unexpected synthetic fact"
    swapDevice path = case path of
      "/fixture/card" -> pure (Just disk)
      "/fixture/card-part" -> pure (Just part)
      "/fixture/other" -> pure (Just (DeviceNumber 8 17))
      _ -> fail "cannot identify synthetic swap source"

replaceRead :: FilePath -> IO String -> LinuxFacts
replaceRead path result = facts {readFact = \p -> if p == path then result else readFact facts p}

replaceDir :: FilePath -> IO [FilePath] -> LinuxFacts
replaceDir path result = facts {listFactDirectory = \p -> if p == path then result else listFactDirectory facts p}

checkPolicy :: IO ()
checkPolicy = do
  let inspect policy = checkIdleDisk policy sys disk
      activeSwap path = header ++ path ++ " partition 1024 32 -2\n"
      mount dev = "2 1 " ++ dev ++ " / /card rw - vfat /dev/fixture rw\n"
      inaccessible path = ioError (mkIOError permissionErrorType "synthetic inaccessible Linux fact" Nothing (Just path))
  check "ordinary idle partition missing from verified inventory" . (== [PartitionIdentity 1 part]) =<< inspect facts
  _ <- inspect (replaceRead swaps (pure (activeSwap "/fixture/other")))
  refuses "whole-disk holder" $ inspect (replaceDir diskHolders (pure ["dm-1"]))
  refuses "partition holder" $ inspect (replaceDir childHolders (pure ["dm-1"]))
  refuses "whole-disk mount" $ inspect (replaceRead mounts (pure (mount "8:32")))
  refuses "partition mount" $ inspect (replaceRead mounts (pure (mount "8:33")))
  refuses "whole-disk swap" $ inspect (replaceRead swaps (pure (activeSwap "/fixture/card")))
  refuses "partition swap" $ inspect (replaceRead swaps (pure (activeSwap "/fixture/card-part")))
  refuses "inaccessible partition index" $ inspect (replaceRead childIndex (inaccessible childIndex))
  refuses "inaccessible partition holders" $ inspect (replaceDir childHolders (inaccessible childHolders))
  refuses "vanished listed child identity" $ inspect (replaceRead childDev (fail "partition disappeared"))
  refuses "malformed partition ID" $ inspect (replaceRead childDev (pure "8::33\n"))
  refuses "partition index disagreement" $ inspect (replaceRead childIndex (pure "2\n"))
  refuses "malformed mountinfo" $ inspect (replaceRead mounts (pure (mount "8,33")))
  refuses "malformed swaps" $ inspect (replaceRead swaps (pure (header ++ "/fixture/card-part partition\n")))
  changes <- newIORef False
  let substituted = facts {readFact = \path ->
        if path == childDev
          then atomicModifyIORef' changes (\changed -> (True, if changed then "8:34\n" else "8:33\n"))
          else readFact facts path}
  refuses "partition identity substituted during inspection" (inspect substituted)

checkDeadline :: FilePath -> IO ()
checkDeadline target = do
  let good = B.pack [22,44,88]
      late = do
        threadDelay 250000
        B.writeFile target (B.singleton 0)
        pure good
  B.writeFile target good
  check "successful worker receipt differs" . (== good) =<< supervise (DeadlineMicros 1000000) (B.readFile target)
  refuses "worker refusal produced a receipt" $ supervise (DeadlineMicros 1000000) (fail "fixture refused media phase")
  started <- getMonotonicTimeNSec
  refuses "late worker produced a receipt" $ supervise (DeadlineMicros 50000) late
  finished <- getMonotonicTimeNSec
  check "timeout waited for the delayed worker result" (finished - started < 240000000)
  threadDelay 270000
  check "timed-out synthetic worker mutated its fixture" . (== good) =<< B.readFile target
  caller <- myThreadId
  _ <- forkIO (threadDelay 45000 >> throwTo caller UserInterrupt)
  refuses "interrupt allowed a valid receipt" $ supervise (DeadlineMicros 1000000) late
  threadDelay 270000
  check "interrupted synthetic worker mutated its fixture" . (== good) =<< B.readFile target

main :: IO ()
main = do
  work <- getEnv "TEST_TMPDIR"
  checkPolicy
  checkDeadline (work </> "supervised-regular-file")
  putStrLn "exact Linux media policy and finite receipt supervision passed on synthetic host facts"
