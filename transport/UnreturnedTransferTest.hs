-- A provider transfer that outlives its own timeout. The LW1 read-ram run on
-- body B (two 4-byte lens words, four passes 500 ms apart) is replayed through
-- the native provider's marshalling against a scripted body, and the third
-- 36-byte D0 control write, the request for 0x00950508 in pass 0, never
-- completes. In one case its call blocks the OS thread in a safe foreign call
-- far beyond the 5000 ms it was given, as the live provider's control write
-- did; in the other the provider gives up on it and reports it unreaped with
-- its trace. Either way the session must journal that the call was not given
-- back, say the camera's state is unknown, stop within the transfer's budget
-- and its grace, and make no further provider call, after sending exactly the
-- frames the live run sent.
module Main (main) where

import Control.Concurrent (rtsSupportsBoundThreads, threadDelay)
import Control.Concurrent.MVar (newMVar, withMVar)
import Control.Exception (SomeException, displayException, try)
import Control.Monad (forever, unless, when)
import Data.IORef
import Data.List (isInfixOf, isPrefixOf)
import Data.Word (Word8)
import Foreign.C (CUInt (..), newCString)
import Foreign.Marshal.Array (peekArray, pokeArray)
import Foreign.Storable (poke)
import GHC.Clock (getMonotonicTimeNSec)
import System.Directory (removeDirectoryRecursive)
import System.FilePath ((</>))
import System.Posix.Files (fileSize, getFileStatus)
import FujiAF.KeyPress (Key (..), defaultHold, runKeyPress)
import FujiAF.KeyPressCamera (KeyEventCamera (..), newKeyEventCamera, stockKeyCameraState)
import FujiAF.Native (NativeCalls (..), nativeApiWith)
import FujiAF.RamPush (reviewedAllocationSize, runRamAlloc)
import FujiAF.ReadRam (mkPacing, mkRamWatch, readRamJournalCapBytes, runReadRam)
import FujiAF.Rehearsal (rehearsalCandidate)
import FujiAF.Routes (RouteWindow (..))
import FujiAF.TestScratch (scratchDirectory)
import FujiAF.Transport
import qualified FujiAF.Broker as P
import RamPushModel (modelApi, newModel)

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

-- How the blocking control write ends: never, as far as the session can wait,
-- with the provider's unreaped status and trace, or with that status once the
-- journal is at its cap, so no line about it can be written.
data Hang = Blocked | Unreaped | UnreapedAtCap deriving (Eq, Show)

unreapedTrace :: String
unreapedTrace = "+3us caller: transfer kind 0 endpoint 0x00 size 12 timeout 5000 ms\n+5500107us caller: still pending at the provider's deadline"

data Run = Run
  { runOutcome :: Either SomeException Int, runElapsedMs :: Int
  , runJournal :: String, runOutgoing :: String, runCalls :: [String] }

lw1 :: FilePath -> Hang -> IO Run
lw1 out hang = do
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
            ordinal <- if take 1 bytes == [0xd0] && drop 8 bytes == [0,36,0x07,0xa1]
              then atomicModifyIORef' d0Count (\n -> (n+1, n+1))
              else pure 0
            case (ordinal == blockingOrdinal, hang) of
              (True, Unreaped) -> pure (fromIntegral providerUnreapedStatus)
              (True, UnreapedAtCap) -> fillJournal >> pure (fromIntegral providerUnreapedStatus)
              (True, Blocked) -> blockingSleep blockSeconds >> poke countPtr (fromIntegral count) >> pure 0
              _ -> poke countPtr (fromIntegral count) >> pure 0
          1 -> do
            frame <- peekArray count buffer
            called ("bulk-out "++P.hexBytes frame)
            writeIORef pending $ case u32 0 frame of
              0x150000 -> IdentityReply
              0x1a0002 -> ConfigReply
              _ -> RamReply (u32 0x1c frame) (u32 0x20 frame)
            poke countPtr (fromIntegral count)
            pure 0
          _ -> do
            called ("bulk-in "++show count)
            bytes <- reply <$> readIORef pending
            pokeArray buffer (take count bytes)
            poke countPtr (fromIntegral (min count (length bytes)))
            pure 0
      providerTraceOf buffer capacity = do
        let bytes = take (fromIntegral capacity) (map (fromIntegral . fromEnum) unreapedTrace)
        pokeArray buffer bytes
        pure (fromIntegral (length bytes))
      -- One well-formed line bringing journal.v1 to its cap less the room of a
      -- release stage-intent line: too little for the -118 outcome or any
      -- longer line, enough for cleanup to reach release if the gate let it.
      fillJournal = do
        size <- fromIntegral . fileSize <$> getFileStatus (out </> "journal.v1")
        let filler = journalLine "0" "test-fill"
            room = length (journalLine widestJournalTick "stage-intent" "release")
        appendFile (out </> "journal.v1")
          (filler (replicate (readRamJournalCapBytes watch - size - length (filler "") - room) 'x'))
      api = nativeApiWith NativeCalls
        { callLoad = pure 0, callInit = pure 0, callList = pure 1
        , callPath = \_ -> pure path, callField = \_ index -> pure (fromIntegral (field (fromIntegral index)))
        , callOpen = \_ -> pure 0, callClaim = pure 0, callTransfer = transfer
        , callRelease = called "release" >> pure 0, callClose = called "close" >> pure 0
        , callExit = called "exit" >> pure 0, callTrace = providerTraceOf }
      watch = either error id (mkRamWatch lensWords =<< mkPacing 4 500)
  ensurePrivateDirectory out
  started <- getMonotonicTimeNSec
  outcome <- try (runReadRam watch realClock api out)
  ended <- getMonotonicTimeNSec
  Run outcome (fromIntegral ((ended - started) `div` 1000000))
    <$> readFile (out </> "journal.v1") <*> readFile (out </> "outgoing.v1") <*> readIORef calls

-- What both endings share: the live run's frames, one provider-unreturned line
-- naming the control write, an uncertain end saying the camera's state is
-- unknown, and nothing sent or released after the write.
checkEnding :: Hang -> Run -> Int -> IO ()
checkEnding hang run limitMs = do
  let label what = show hang++": "++what
      hung = "dispatch "++show (last lw1Outgoing)
      outcome = either displayException show (runOutcome run)
      unknown = "the camera's state after that call is unknown; power-cycle the camera before any further session"
      journal = runJournal run
      seen = runCalls run
  check (label ("the session ended "++show (runElapsedMs run)++" ms after it started, not within "++show limitMs
                ++" ms; the control write held it ("++outcome++")"))
    (runElapsedMs run < limitMs)
  -- The cleanup that follows is refused, and its refusal names the call.
  check (label ("the session stops uncertain, naming the outstanding call: "++outcome))
    (either (const True) (const False) (runOutcome run)
     && "cleanup uncertain" `isInfixOf` outcome && ("provider call outstanding since "++hung) `isInfixOf` outcome)
  check (label "outgoing.v1 holds exactly the LW1 run's frames")
    (bodies "outgoing-before-dispatch" (runOutgoing run) == map outgoingBody lw1Outgoing)
  check (label "the unreturned call is journaled once, naming the control write and the camera's unknown state")
    (map (takeWhile (/= ';')) (bodies "provider-unreturned" journal) == [hung]
     && all (unknown `isInfixOf`) (bodies "provider-unreturned" journal))
  check (label "the control write is the last stage begun and never completes")
    (last (bodies "stage-intent" journal) == hung && last (bodies "stage-complete" journal) /= hung)
  check (label "the uncertain end says the camera's state is unknown")
    (any (unknown `isInfixOf`) (bodies "session-uncertain" journal))
  check (label ("no provider call follows the control write: "++show (drop (length seen - 3) seen)))
    (last seen == "control "++P.hexBytes (P.control 0xd0 36 sid) && not (any ("release" `isPrefixOf`) seen))

-- The native provider over a scripted device, holding one lock across every
-- entry point as transport/usb holds its SESSION mutex: transfer `hangAt` takes
-- the lock and never returns, so a later release, close or exit would wait on
-- it forever.
lockedProvider :: (P.Transfer -> IO (Int,[Word8])) -> Int -> IORef [String] -> IO UsbApi
lockedProvider device hangAt calls = do
  lock <- newMVar ()
  sent <- newIORef (0::Int)
  path <- newCString (physicalPath rehearsalCandidate)
  let d = descriptors rehearsalCandidate
      fields = [ vid rehearsalCandidate, pid rehearsalCandidate, configuration d, interfaceNumber d, alternateSetting d
               , interfaceClass d, interfaceSubclass d, interfaceProtocol d, inputEndpoint d, outputEndpoint d
               , inputPacketSize d, outputPacketSize d, length (extraEndpoints d) ]
               ++ concat [[a,b,c,e] | (a,b,c,e) <- extraEndpoints d]
      field index
        | index == 37 = inputInterval d
        | index == 38 = outputInterval d
        | index < length fields = fields !! index
        | otherwise = 0
      locked name = withMVar lock (\_ -> modifyIORef' calls (++[name]) >> pure 0)
      transfer kind endpoint buffer size _ countPtr = withMVar lock $ \_ -> do
        ordinal <- atomicModifyIORef' sent (\n -> (n+1, n+1))
        when (ordinal == hangAt) (modifyIORef' calls (++["hung"]) >> forever (threadDelay 1000000))
        let count = fromIntegral size
        packet <- case kind of
          0 -> P.controlTransfer <$> peekArray count buffer
          1 -> P.BulkOut (fromIntegral endpoint) <$> peekArray count buffer
          _ -> pure (P.BulkIn (fromIntegral endpoint) count)
        (transferred,bytes) <- device packet
        pokeArray buffer (take count bytes)
        poke countPtr (fromIntegral transferred)
        pure 0
  pure (nativeApiWith NativeCalls
    { callLoad = pure 0, callInit = pure 0, callList = pure 1
    , callPath = \_ -> pure path, callField = \_ index -> pure (fromIntegral (field (fromIntegral index)))
    , callOpen = \_ -> pure 0, callClaim = pure 0, callTransfer = transfer
    , callRelease = locked "release", callClose = locked "close", callExit = locked "exit"
    , callTrace = \_ _ -> pure 0 })

-- An operation whose own host cleanup runs after the hung transfer: it must
-- end within the transfer's budget and grace with the call journaled as
-- unreturned, and must not reach release, close or exit behind the lock.
checkLockedCleanup :: String -> FilePath -> (P.Transfer -> IO (Int,[Word8])) -> (UsbApi -> FilePath -> IO String) -> IO ()
checkLockedCleanup name out device operation = do
  calls <- newIORef []
  api <- lockedProvider device 20 calls
  ensurePrivateDirectory out
  started <- getMonotonicTimeNSec
  outcome <- try (operation api out) :: IO (Either SomeException String)
  ended <- getMonotonicTimeNSec
  journal <- readFile (out </> "journal.v1")
  seen <- readIORef calls
  let elapsedMs = fromIntegral ((ended - started) `div` 1000000) :: Int
      result = either displayException id outcome
  check (name++": the transfer hung") ("hung" `elem` seen)
  check (name++": ended "++show elapsedMs++" ms after it started, within "++show (transferTimeoutMs + 3000)++" ms ("++result++")")
    (elapsedMs < transferTimeoutMs + 3000)
  check (name++": the hung call is journaled as unreturned") (length (bodies "provider-unreturned" journal) == 1)
  check (name++": no release, close or exit after the hung call: "++show seen) (seen == ["hung"])
  check (name++": the outcome names the outstanding call: "++result) ("provider call outstanding since" `isInfixOf` result)

main :: IO ()
main = do
  check "the watchdog needs the threaded RTS this test is built with" rtsSupportsBoundThreads
  dir <- scratchDirectory "fuji-af-unreturned-transfer-"
  blocked <- lw1 (dir </> "blocked") Blocked
  -- The transfer's 5000 ms, the session's 1000 ms grace, and slack for scheduling.
  checkEnding Blocked blocked (transferTimeoutMs + 1000 + 2000)
  check "Blocked: no native outcome follows the blocked dispatch"
    (length (bodies "native-outcome" (runJournal blocked)) == length lw1Outgoing - 1 + 4)
  unreaped <- lw1 (dir </> "unreaped") Unreaped
  checkEnding Unreaped unreaped 2000
  check "Unreaped: the unreaped status is the outcome after the live run's fourteen"
    (length (bodies "native-outcome" (runJournal unreaped)) == length lw1Outgoing + 4
     && last (bodies "native-outcome" (runJournal unreaped)) == show (providerUnreapedStatus,0::Int,"" :: String))
  check "Unreaped: the provider's trace is journaled once, after that outcome"
    (bodies "provider-trace" (runJournal unreaped) == [unreapedTrace])
  atCap <- lw1 (dir </> "unreaped-at-cap") UnreapedAtCap
  let atCapOutcome = either displayException show (runOutcome atCap)
      atCapSeen = runCalls atCap
  check ("UnreapedAtCap: ended within 2000 ms, not "++show (runElapsedMs atCap)) (runElapsedMs atCap < 2000)
  check ("UnreapedAtCap: no provider call follows the write: "++show (drop (length atCapSeen - 3) atCapSeen))
    (last atCapSeen == "control "++P.hexBytes (P.control 0xd0 36 sid) && not (any (`elem` ["release","close","exit"]) atCapSeen))
  check "UnreapedAtCap: outgoing.v1 holds exactly the LW1 run's frames"
    (bodies "outgoing-before-dispatch" (runOutgoing atCap) == map outgoingBody lw1Outgoing)
  check "UnreapedAtCap: the full journal holds no line about the unreaped write"
    (null (bodies "provider-unreturned" (runJournal atCap)) && length (bodies "native-outcome" (runJournal atCap)) == length lw1Outgoing - 1 + 4)
  check ("UnreapedAtCap: the cleanup is refused at the gate: "++atCapOutcome)
    (("provider call outstanding since dispatch "++show (last lw1Outgoing)) `isInfixOf` atCapOutcome)
  camera <- newKeyEventCamera stockKeyCameraState (pure 0)
  checkLockedCleanup "press-key" (dir </> "press-key") (\packet -> usbTransfer (keyCameraApi camera) packet transferTimeoutMs)
    (\api out -> show <$> runKeyPress KeyHalfPress defaultHold realClock api out)
  model <- newModel Nothing
  checkLockedCleanup "ram-alloc" (dir </> "ram-alloc") (\packet -> usbTransfer (modelApi model) packet transferTimeoutMs)
    (\api out -> show <$> runRamAlloc reviewedAllocationSize realClock api out)
  removeDirectoryRecursive dir
  putStrLn ("unreturned transfer: a blocked control write ended the session after "++show (runElapsedMs blocked)
            ++" ms and an unreaped one after "++show (runElapsedMs unreaped)
            ++" ms, each journaled as provider-unreturned with no further provider call;"
            ++" press-key's and ram-alloc's host cleanup stopped at the gate behind a held provider lock")
