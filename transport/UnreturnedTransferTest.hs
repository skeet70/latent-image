-- A provider transfer that outlives its own timeout. The LW1 read-ram run on
-- body B (two 4-byte lens words, four passes 500 ms apart) is replayed through
-- the native provider's marshalling against a scripted body, and the third
-- 36-byte D0 control write, the request for 0x00950508 in pass 0, blocks its
-- OS thread in a safe foreign call far beyond the 5000 ms it was given, as the
-- live provider's control write did. The session must journal that the call
-- did not return, stop within the transfer's budget and its grace, and make no
-- further provider call, after sending exactly the frames the live run sent.
module Main (main) where

import Control.Concurrent (rtsSupportsBoundThreads)
import Control.Exception (SomeException, displayException, try)
import Control.Monad (unless, when)
import Data.IORef
import Data.List (isInfixOf, isPrefixOf)
import Data.Word (Word8)
import Foreign.C (CUInt (..), newCString)
import Foreign.Marshal.Array (peekArray, pokeArray)
import Foreign.Storable (poke)
import GHC.Clock (getMonotonicTimeNSec)
import System.Directory (removeDirectoryRecursive)
import System.FilePath ((</>))
import FujiAF.Native (NativeCalls (..), nativeApiWith)
import FujiAF.ReadRam (mkPacing, mkRamWatch, runReadRam)
import FujiAF.Routes (RouteWindow (..))
import FujiAF.TestScratch (scratchDirectory)
import FujiAF.Transport
import qualified FujiAF.Broker as P

-- Blocks the calling OS thread, as nusb's wait for an unreaped control request does.
foreign import ccall safe "unistd.h sleep" blockingSleep :: CUInt -> IO CUInt

check :: String -> Bool -> IO ()
check label yes = unless yes (error label)

le32 :: Int -> [Word8]
le32 value = [fromIntegral ((value `div` 256^index) `mod` 256) | index <- [0..3::Int]]

u32 :: Int -> [Word8] -> Int
u32 at bytes = sum [fromIntegral byte * 256^index | (index,byte) <- zip [0..3::Int] (take 4 (drop at bytes))]

-- Body B's endpoints and the session identifier of the LW1 run.
bodyCandidate :: Candidate
bodyCandidate = Candidate "005:2" 0x04cb 0xff80 (Descriptors 1 0 0 255 0 0 0x82 1 512 512 0 0 [])

sid :: Int
sid = 0x07a1

lensWords :: [RouteWindow]
lensWords =
  [ RouteWindow 0 0x009504d4 4 "stock S1 gate lens word"
  , RouteWindow 1 0x00950508 4 "second lens word" ]

-- The control write that blocks: the third 36-byte D0, the second RAM request.
blockingOrdinal :: Int
blockingOrdinal = 3

-- How long the blocking call holds its thread: far past the transfer's budget.
blockSeconds :: CUInt
blockSeconds = 30

-- The frames the LW1 run's outgoing.v1 carries, in order, the last one never returning.
lw1Outgoing :: [P.Transfer]
lw1Outgoing =
  [ P.controlTransfer (P.control 0xc0 8 0)
  , P.controlTransfer (P.control 0xd0 32 sid), P.BulkOut 1 P.identityPacket
  , P.controlTransfer (P.control 0xd1 128 sid)
  , P.controlTransfer (P.control 0xd0 36 sid)
  , P.BulkOut 1 ([2,0,26,0] ++ replicate 12 0 ++ [2,0,0,0, 1,0,0,0] ++ replicate 8 0 ++ [0,1,0,0])
  , P.controlTransfer (P.control 0xd1 292 sid)
  , P.controlTransfer (P.control 0xd0 36 sid)
  , P.BulkOut 1 ([1,0,32,0] ++ replicate 12 0 ++ [2,0,0,0] ++ replicate 8 0 ++ le32 0x009504d4 ++ le32 4)
  , P.controlTransfer (P.control 0xd1 40 sid)
  , P.controlTransfer (P.control 0xd0 36 sid) ]

outgoingBody :: P.Transfer -> String
outgoingBody packet = case packet of
  P.ControlWrite _ _ _ _ bytes -> show packet++";bytes="++P.hexBytes bytes
  P.BulkOut _ bytes -> show packet++";bytes="++P.hexBytes bytes
  P.BulkIn _ _ -> show packet

-- The journal body of every line of one kind, in order.
bodies :: String -> String -> [String]
bodies kind journal =
  [ body | line <- lines journal, let (_,_,_,k,body) = read line :: (Int,String,String,String,String), k == kind ]

-- A synthetic body answering the read-only read-ram exchange; replies follow
-- the last bulk OUT. Window 0 carries 0xf7 = 1 and RAM reads zero.
data Pending = OpenReply | IdentityReply | ConfigReply | RamReply Int Int

main :: IO ()
main = do
  check "the watchdog needs the threaded RTS this test is built with" rtsSupportsBoundThreads
  dir <- scratchDirectory "fuji-af-unreturned-transfer-"
  let out = dir </> "session"
  path <- newCString (physicalPath bodyCandidate)
  pending <- newIORef OpenReply
  d0Count <- newIORef (0::Int)
  calls <- newIORef ([] :: [String])
  let d = descriptors bodyCandidate
      fields = [ vid bodyCandidate, pid bodyCandidate, configuration d, interfaceNumber d, alternateSetting d
               , interfaceClass d, interfaceSubclass d, interfaceProtocol d, inputEndpoint d, outputEndpoint d
               , inputPacketSize d, outputPacketSize d, 0 ]
      field index
        | index == 37 = inputInterval d
        | index == 38 = outputInterval d
        | index < length fields = fields !! index
        | otherwise = 0
      called name = modifyIORef' calls (++[name])
      reply request = case request of
        OpenReply -> [0xa1,0x07,0,0,0,0,1,0]
        IdentityReply -> [0,0,0x15,0] ++ replicate 12 0 ++ [88,0,45,0,77,0,49,0] ++ replicate 104 0
        ConfigReply -> concatMap le32 [0x1a0002,0,0,0,2,1,0,0,256] ++ [if index == 0xf7 then 1 else 0x5a | index <- [0..255::Int]]
        RamReply address size -> concatMap le32 [0x200001,0,0,0,2,0,0,address,size] ++ replicate size 0
      transfer kind _ buffer size _ countPtr = do
        let count = fromIntegral size
        case kind of
          0 -> do
            bytes <- peekArray count buffer
            called ("control "++P.hexBytes bytes)
            when (take 1 bytes == [0xc0]) (writeIORef pending OpenReply)
            when (take 1 bytes == [0xd0] && drop 8 bytes == [0,36,0x07,0xa1]) $ do
              ordinal <- atomicModifyIORef' d0Count (\n -> (n+1, n+1))
              when (ordinal == blockingOrdinal) (() <$ blockingSleep blockSeconds)
            poke countPtr (fromIntegral count)
          1 -> do
            frame <- peekArray count buffer
            called ("bulk-out "++P.hexBytes frame)
            writeIORef pending $ case u32 0 frame of
              0x150000 -> IdentityReply
              0x1a0002 -> ConfigReply
              _ -> RamReply (u32 0x1c frame) (u32 0x20 frame)
            poke countPtr (fromIntegral count)
          _ -> do
            called ("bulk-in "++show count)
            bytes <- reply <$> readIORef pending
            pokeArray buffer (take count bytes)
            poke countPtr (fromIntegral (min count (length bytes)))
        pure 0
      api = nativeApiWith NativeCalls
        { callLoad = pure 0, callInit = pure 0, callList = pure 1
        , callPath = \_ -> pure path, callField = \_ index -> pure (fromIntegral (field (fromIntegral index)))
        , callOpen = \_ -> pure 0, callClaim = pure 0, callTransfer = transfer
        , callRelease = called "release" >> pure 0, callClose = called "close" >> pure 0
        , callExit = called "exit" >> pure 0 }
      watch = either error id (mkRamWatch lensWords =<< mkPacing 4 500)
  ensurePrivateDirectory out
  started <- getMonotonicTimeNSec
  outcome <- try (runReadRam watch realClock api out) :: IO (Either SomeException Int)
  ended <- getMonotonicTimeNSec
  let elapsedMs = fromIntegral ((ended - started) `div` 1000000) :: Int
      -- The transfer's 5000 ms, the session's 1000 ms grace, and slack for scheduling.
      limitMs = transferTimeoutMs + 1000 + 2000
  check ("the session ended "++show elapsedMs++" ms after it started, not within "++show limitMs
         ++" ms; the blocked control write held it ("++either displayException show outcome++")")
    (elapsedMs < limitMs)
  let hung = "dispatch "++show (last lw1Outgoing)
  -- The cleanup that follows is refused, and its refusal names the call.
  check ("the session stops uncertain, naming the outstanding call: "++either displayException show outcome)
    (either (isInfixOf "cleanup uncertain" . displayException) (const False) outcome
     && either (isInfixOf ("provider call outstanding since "++hung) . displayException) (const False) outcome)
  journal <- readFile (out </> "journal.v1")
  outgoing <- readFile (out </> "outgoing.v1")
  check "outgoing.v1 holds exactly the LW1 run's frames"
    (bodies "outgoing-before-dispatch" outgoing == map outgoingBody lw1Outgoing)
  check "the unreturned call is journaled once, naming the blocked control write"
    (map (takeWhile (/= ';')) (bodies "provider-unreturned" journal) == [hung])
  check "the blocked dispatch is the last stage begun and never completes"
    (last (bodies "stage-intent" journal) == hung && last (bodies "stage-complete" journal) /= hung)
  check "no native outcome follows the blocked dispatch"
    (length (bodies "native-outcome" journal) == length lw1Outgoing - 1 + 4)
  check "the session journals its uncertain end" (not (null (bodies "session-uncertain" journal)))
  seen <- readIORef calls
  check ("no provider call follows the blocked control write: "++show (drop (length seen - 3) seen))
    (last seen == "control "++P.hexBytes (P.control 0xd0 36 sid) && not (any ("release" `isPrefixOf`) seen))
  removeDirectoryRecursive dir
  putStrLn ("unreturned transfer: the blocked control write ended the session after "++show elapsedMs
            ++" ms with provider-unreturned journaled and no further provider call")
