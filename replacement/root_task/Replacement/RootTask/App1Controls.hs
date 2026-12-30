-- | Forced paths in an APP1 image, for an emulator run only.
module Replacement.RootTask.App1Controls
  ( Control (..)
  , controlNames
  , parseControl
  , controlChanges
  , controlState
  ) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.List (isSuffixOf)
import Data.Word (Word32)
import Numeric (readHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, call, callsTo, jump, sliceOf, wordAt)

data Control
  = FullHandleTable  -- ^ the first open finds no free handle slot
  | RoutePanic  -- ^ the first mediamsg request fails the route's bounds check
  | DeferNoCount  -- ^ a deferred request is not counted, so no drain replays it
  | InterceptKeepsCallback  -- ^ the interceptor leaves the client's callback behind
  | DeferredDrain
    -- ^ before the last primary-class close, routing holds back a message no worker takes, and the close then replays it
  | HeldSender
    -- ^ the first loader request finds the sender held, and the holder's release comes after its fourth sleep in the wait
  | TwoCallers
    -- ^ the second loader request holds the sender asleep until Task 60 has asked for the same kind and met it
  deriving (Eq, Show, Enum, Bounded)

controlNames :: [(String, Control)]
controlNames = zip ["full-handle-table", "route-panic", "defer-no-count", "intercept-keeps-callback", "deferred-drain", "held-sender", "two-callers"] [minBound ..]

parseControl :: String -> Maybe Control
parseControl name = lookup name controlNames

-- | The loader section's zero bytes above its BSS that the sender controls use, and their state words. `HeldSender`: armed,
-- sleeps in the wait. `TwoCallers`: requests, Task 60 met (1, then 2 once the holder saw it), kind, the holder's
-- remaining ticks, Task 60's hook ran, its remaining ticks, its request's result.
controlCode, controlState, controlEnd :: Word32
controlCode = 0xad2000
controlState = 0xad2200
controlEnd = 0xad2240

-- | The changes a control makes to an image that carries the loader and, for the first four, the media
-- route. `DeferredDrain` works on stock's routing and on the owned route alike.
controlChanges :: Control -> B.ByteString -> B.ByteString -> Either String [Change]
controlChanges control symbols boot = case control of
  FullHandleTable -> force 0xae1990 0xe3a00000 =<< jump 0xae1990 0xae19cc
  RoutePanic -> do
    route <- call 0xae84cc 0xae1b80
    force 0xae84cc route =<< jump 0xae84cc 0xae85b8
  DeferNoCount -> force 0xae1a9c 0xe2800001 noOperation  -- add r0, r0, #1
  InterceptKeepsCallback -> force 0xae7138 0xe584000c noOperation  -- str r0, [r4, #12]
  DeferredDrain -> do
    unless (callsTo boot routeCall stockRoute) (Left "Task 101 does not call stock's routing entry")
    hook <- call routeCall controlCode
    inject <- call (controlCode + 0x34) stockRoute
    resume <- jump (controlCode + 0x48) stockRoute
    place [at routeCall hook] (deferredDrain inject resume)
  HeldSender -> do
    (request, delay, held, flags) <- loader
    resume <- jump (controlCode + 0x38) request
    sleep <- call (controlCode + 0x40) stockDelay
    enter <- jump requestEntry controlCode
    hook <- call delay (controlCode + 0x3c)
    place [at requestEntry enter, at delay hook] (heldSender resume sleep ++ flags ++ [held, controlState])
  TwoCallers -> do
    (request, _, held, flags) <- loader
    receive <- symbol "6native12receive_once"
    site <- only "the loader task's receive call" . callsIn receive =<< extent "xm1_loading_task"
    resume <- jump (controlCode + 0x80) request
    holderSleep <- call (controlCode + 0x48) stockDelay
    receiveCall <- call (controlCode + 0x88) receive
    callerSleep <- call (controlCode + 0xc8) stockDelay
    ask <- call (controlCode + 0xf4) request
    enter <- jump requestEntry controlCode
    hook <- call site (controlCode + 0x84)
    place [at requestEntry enter, at site hook] (twoCallers resume holderSleep receiveCall callerSleep ask ++ flags ++ [held, controlState])
  where
    at pc = Change pc (wordAt boot pc)
    noOperation = 0xe1a00000  -- mov r0, r0
    force pc expected new = do
      unless (wordAt boot pc == expected && wordAt boot 0xae0064 == 0xe3a01007 && wordAt boot 0x72157c == 0xe3a010ed)
        (Left "the control's parent does not carry the media route")
      pure [at pc new]
    place hooks code = do
      unless (B.all (== 0) (sliceOf boot controlCode controlEnd)) (Left "the control's code would replace nonzero bytes")
      pure (hooks ++ zipWith at [controlCode, controlCode + 4 ..] code)
    loader = do
      request <- symbol "xm1_loading_legacy_request"
      unless (branchTarget requestEntry (wordAt boot requestEntry) == Just request) (Left "stock's request entry does not reach the loader")
      delay <- only "the sender wait's sleep" . callsIn stockDelay =<< extent "11SenderGuard4wait"
      ready <- symbol "6native12SENDER_READY.0"
      held <- symbol "6native15SENDER_BORROWED"
      pure (request, delay, held, [ready])
    callsIn target (low, size) = [pc | pc <- [low, low + 4 .. low + size - 4], callsTo boot pc target]
    symbol name = fst <$> extent name
    extent :: String -> Either String (Word32, Word32)
    extent name = only ("symbol " ++ name)
      [ (low, bytes)
      | [start, size, _, full] <- map (words . BC.unpack) (BC.lines symbols), name `isSuffixOf` full, [(low, "")] <- [readHex start], [(bytes, "")] <- [readHex size] ]
    only what found = case found of [one] -> Right one; _ -> Left (what ++ " is not unique")

requestEntry, stockDelay, routeCall, stockRoute :: Word32
requestEntry = 0x73ac94
stockDelay = 0x723ce8
routeCall = 0x7217c0
stockRoute = 0x721578

deferredDrain :: Word32 -> Word32 -> [Word32]
deferredDrain inject resume =
  [ 0xe92d4010  -- push {r4, lr}
  , 0xe1a04000  -- mov r4, r0
  , 0xe1d410b0  -- ldrh r1, [r4]
  , 0xe3022c1a  -- movw r2, #0x2c1a       a primary-class close
  , 0xe1510002  -- cmp r1, r2
  , 0x059f3030  -- ldreq r3, =session
  , 0x05931000  -- ldreq r1, [r3]
  , 0x03510002  -- cmpeq r1, #2           with the primary class active
  , 0x0593100c  -- ldreq r1, [r3, #12]
  , 0x03510001  -- cmpeq r1, #1           and one handle open
  , 0x1a000004  -- bne route
  , 0xe5831000  -- str r1, [r3]           the alternate class
  , 0xe28f0018  -- adr r0, message
  , inject
  , 0xe3021c30  -- movw r1, #0x2c30       the same close in that class
  , 0xe1c410b0  -- strh r1, [r4]
  , 0xe1a00004  -- route: mov r0, r4
  , 0xe8bd4010  -- pop {r4, lr}
  , resume
  , 0x0091027c  -- session
  , 0x1c652c3f, 8, controlCode + 0x5c, 0x11111111, 0x22222222 ]  -- message: code 0x2c3f, 8 bytes, payload

heldSender :: Word32 -> Word32 -> [Word32]
heldSender resume sleep =
  [ 0xe92d4007  -- push {r0, r1, r2, lr}      at the request entry
  , 0xe59f105c  -- ldr r1, =SENDER_READY
  , 0xe5d10000  -- ldrb r0, [r1]
  , 0xe3500000  -- cmp r0, #0
  , 0x0a000007  -- beq out
  , 0xe59f1054  -- ldr r1, =state
  , 0xe5910000  -- ldr r0, [r1]
  , 0xe3500000  -- cmp r0, #0
  , 0x1a000003  -- bne out
  , 0xe3a00001  -- mov r0, #1
  , 0xe5810000  -- str r0, [r1]
  , 0xe59f1038  -- ldr r1, =SENDER_BORROWED
  , 0xe5810000  -- str r0, [r1]
  , 0xe8bd4007  -- out: pop {r0, r1, r2, lr}
  , resume
  , 0xe92d4010  -- push {r4, lr}              for the wait's sleep
  , sleep
  , 0xe59f4024  -- ldr r4, =state
  , 0xe5941004  -- ldr r1, [r4, #4]
  , 0xe2811001  -- add r1, r1, #1
  , 0xe5841004  -- str r1, [r4, #4]
  , 0xe3510004  -- cmp r1, #4
  , 0x059f200c  -- ldreq r2, =SENDER_BORROWED
  , 0x03a03000  -- moveq r3, #0
  , 0x05823000  -- streq r3, [r2]
  , 0xe8bd8010 ]  -- pop {r4, pc}

twoCallers :: Word32 -> Word32 -> Word32 -> Word32 -> Word32 -> [Word32]
twoCallers resume holderSleep receiveCall callerSleep ask =
  [ 0xe92d401f  -- push {r0, r1, r2, r3, r4, lr}    at the request entry
  , 0xe59f10f4  -- ldr r1, =SENDER_READY
  , 0xe5d11000  -- ldrb r1, [r1]
  , 0xe3510000  -- cmp r1, #0
  , 0x0a000019  -- beq out
  , 0xe59f40ec  -- ldr r4, =state
  , 0xe5941000  -- ldr r1, [r4]
  , 0xe2811001  -- add r1, r1, #1
  , 0xe5841000  -- str r1, [r4]
  , 0xe3510002  -- cmp r1, #2
  , 0x1a000013  -- bne out
  , 0xe5840008  -- str r0, [r4, #8]
  , 0xe59f10cc  -- ldr r1, =SENDER_BORROWED
  , 0xe3a00001  -- mov r0, #1
  , 0xe5810000  -- str r0, [r1]
  , 0xe3a000c8  -- mov r0, #200
  , 0xe584000c  -- str r0, [r4, #12]
  , 0xe3a00001  -- hold: mov r0, #1
  , holderSleep
  , 0xe5940004  -- ldr r0, [r4, #4]
  , 0xe3500001  -- cmp r0, #1
  , 0x03a00002  -- moveq r0, #2
  , 0x05840004  -- streq r0, [r4, #4]
  , 0x03a00004  -- moveq r0, #4
  , 0x0584000c  -- streq r0, [r4, #12]
  , 0xe594000c  -- ldr r0, [r4, #12]
  , 0xe2500001  -- subs r0, r0, #1
  , 0xe584000c  -- str r0, [r4, #12]
  , 0x1afffff3  -- bne hold
  , 0xe59f1088  -- ldr r1, =SENDER_BORROWED
  , 0xe5810000  -- str r0, [r1]
  , 0xe8bd401f  -- out: pop {r0, r1, r2, r3, r4, lr}
  , resume
  , 0xe92d4010  -- push {r4, lr}                    for Task 60's receive
  , receiveCall
  , 0xe59f4074  -- ldr r4, =state
  , 0xe5940010  -- ldr r0, [r4, #16]
  , 0xe3500000  -- cmp r0, #0
  , 0x1a000017  -- bne done
  , 0xe3a00001  -- mov r0, #1
  , 0xe5840010  -- str r0, [r4, #16]
  , 0xe3a000c8  -- mov r0, #200
  , 0xe5840014  -- str r0, [r4, #20]
  , 0xe5940000  -- poll: ldr r0, [r4]
  , 0xe3500002  -- cmp r0, #2
  , 0xa59f1048  -- ldrge r1, =SENDER_BORROWED
  , 0xa5910000  -- ldrge r0, [r1]
  , 0xa3500001  -- cmpge r0, #1
  , 0x0a000006  -- beq meet
  , 0xe3a00001  -- mov r0, #1
  , callerSleep
  , 0xe5940014  -- ldr r0, [r4, #20]
  , 0xe2500001  -- subs r0, r0, #1
  , 0xe5840014  -- str r0, [r4, #20]
  , 0x1afffff3  -- bne poll
  , 0xea000006  -- b done
  , 0xe3a00001  -- meet: mov r0, #1
  , 0xe5840004  -- str r0, [r4, #4]
  , 0xe5940008  -- ldr r0, [r4, #8]
  , 0xe3a01000  -- mov r1, #0
  , 0xe3a02000  -- mov r2, #0
  , ask
  , 0xe5840018  -- str r0, [r4, #24]
  , 0xe8bd8010 ]  -- done: pop {r4, pc}
